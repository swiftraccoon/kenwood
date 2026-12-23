//! Rules for output that a screen reader reads line by line.
//!
//! A program follows them by printing whole sentences or `Label: value` lines
//! with [`Layout::Ascii`](crate::Layout::Ascii) through
//! [`aprintln!`](crate::aprintln). Its tests pass the captured output to
//! [`check_output`], which knows the eight rules that text alone can break. The
//! other six concern the behavior of commands or the source of the program, and
//! the program tests them itself.
//!
//! These are the rules of the programs in this workspace. Passing them is no
//! certificate of accessibility.

use std::fmt;

use crate::layout::WIDTH;

/// Frequency in words, with as many digits after the point as it needs.
///
/// There is at least one digit after the point.
///
/// ```
/// use cli_console::accessibility::megahertz;
/// assert_eq!(megahertz(146_520_000), "146.52 megahertz");
/// assert_eq!(megahertz(146_000_000), "146.0 megahertz");
/// ```
#[must_use]
pub fn megahertz(hertz: u32) -> String {
    let fraction = format!("{:06}", hertz % 1_000_000);
    let digits = match fraction.trim_end_matches('0') {
        "" => "0",
        digits => digits,
    };
    format!("{}.{digits} megahertz", hertz / 1_000_000)
}

/// Rule for the output of a program.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    /// R1: every byte is printable ASCII (0x20 to 0x7E) or the end of a line.
    AsciiOnly,
    /// R2: a line has at most 80 characters.
    LineLength,
    /// R3: there are no ANSI escape sequences.
    NoAnsi,
    /// R4: a line that reports an error begins with `Error: `.
    ErrorPrefix,
    /// R5: a line that warns begins with `Warning: `.
    WarningPrefix,
    /// R6: a command that changes something confirms the change. Needs tests of
    /// the commands.
    ConfirmOnSet,
    /// R7: a list ends with the number of its items. Needs tests of the
    /// commands.
    ListCountSummary,
    /// R8: a colon separates a label from its value.
    LabelColonValue,
    /// R9: switches are `on` or `off`, never `true`, `false`, `1` or `0`.
    BooleanWords,
    /// R10: every message is a complete line. Needs a check of the source.
    NoNakedPrint,
    /// R11: nothing moves the cursor or redraws a line. Needs a check that the
    /// source prints through [`emit`](crate::emit) only.
    NoCursorMoves,
    /// R12: units are words, such as megahertz and watts.
    UnitsSpelledOut,
    /// R13: only the console prints the time before a line. Needs a check of
    /// the source.
    NoAdHocTimestamps,
    /// R14: messages for the operator go to stdout, and diagnostics to stderr.
    /// Needs a check of the source.
    StdoutStderrSeparation,
}

impl Rule {
    /// Whether captured text alone can check this rule.
    #[must_use]
    pub const fn is_line_level(self) -> bool {
        matches!(
            self,
            Self::AsciiOnly
                | Self::LineLength
                | Self::NoAnsi
                | Self::ErrorPrefix
                | Self::WarningPrefix
                | Self::LabelColonValue
                | Self::BooleanWords
                | Self::UnitsSpelledOut
        )
    }

    /// Short name, from `R1` to `R14`.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::AsciiOnly => "R1",
            Self::LineLength => "R2",
            Self::NoAnsi => "R3",
            Self::ErrorPrefix => "R4",
            Self::WarningPrefix => "R5",
            Self::ConfirmOnSet => "R6",
            Self::ListCountSummary => "R7",
            Self::LabelColonValue => "R8",
            Self::BooleanWords => "R9",
            Self::NoNakedPrint => "R10",
            Self::NoCursorMoves => "R11",
            Self::UnitsSpelledOut => "R12",
            Self::NoAdHocTimestamps => "R13",
            Self::StdoutStderrSeparation => "R14",
        }
    }

    /// Name of the rule in a few words, for a report.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::AsciiOnly => "ASCII only",
            Self::LineLength => "line under 80 chars",
            Self::NoAnsi => "no ANSI escapes",
            Self::ErrorPrefix => "error prefix",
            Self::WarningPrefix => "warning prefix",
            Self::ConfirmOnSet => "confirm after set",
            Self::ListCountSummary => "list count summary",
            Self::LabelColonValue => "label colon value",
            Self::BooleanWords => "booleans as words",
            Self::NoNakedPrint => "no naked print",
            Self::NoCursorMoves => "no cursor or spinners",
            Self::UnitsSpelledOut => "units spelled out",
            Self::NoAdHocTimestamps => "timestamps only via aprintln",
            Self::StdoutStderrSeparation => "stdout and stderr separated",
        }
    }
}

/// Line of the output that breaks a rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// Broken rule.
    pub rule: Rule,
    /// Number of the line in the checked text, starting at zero.
    pub line: usize,
    /// What is wrong in the line.
    pub message: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}: line {}: {}",
            self.rule.id(),
            self.rule.description(),
            self.line,
            self.message,
        )
    }
}

/// Violations in a checked line or text; there is at least one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckError {
    violations: Vec<Violation>,
}

impl CheckError {
    /// All violations in the order of the text.
    #[must_use]
    pub fn violations(&self) -> &[Violation] {
        &self.violations
    }

    /// All violations in the order of the text, as an owned list.
    #[must_use]
    pub fn into_violations(self) -> Vec<Violation> {
        self.violations
    }
}

impl fmt::Display for CheckError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} output rule violations",
            self.violations.len()
        )
    }
}

impl std::error::Error for CheckError {}

/// Unit symbols that R12 rejects.
const BAD_UNITS: &[&str] = &["MHz", "kHz", "GHz", "Hz", "mW", "kW", "dB"];

/// R3: reject any ANSI control sequence, identified by ESC (0x1B).
/// Returns `true` if an ESC byte was found and a violation pushed.
fn check_r3_no_ansi(line: &str, violations: &mut Vec<Violation>) -> bool {
    line.as_bytes()
        .iter()
        .position(|&b| b == 0x1B)
        .is_some_and(|offset| {
            violations.push(Violation {
                rule: Rule::NoAnsi,
                line: 0,
                message: format!("ESC byte at offset {offset}"),
            });
            true
        })
}

/// R1: reject any byte outside printable ASCII (0x20-0x7E).
fn check_r1_ascii(line: &str, violations: &mut Vec<Violation>) {
    for (offset, byte) in line.as_bytes().iter().enumerate() {
        if !(0x20..=0x7E).contains(byte) {
            violations.push(Violation {
                rule: Rule::AsciiOnly,
                line: 0,
                message: format!("byte 0x{byte:02X} at offset {offset}"),
            });
            // One R1 violation per line is enough to signal the problem;
            // reporting every non-ASCII byte on a line with many would
            // drown the output.
            break;
        }
    }
}

/// R2: reject lines longer than [`WIDTH`] characters.
fn check_r2_line_length(line: &str, violations: &mut Vec<Violation>) {
    let char_count = line.chars().count();
    if char_count > WIDTH {
        violations.push(Violation {
            rule: Rule::LineLength,
            line: 0,
            message: format!("{char_count} characters (max {WIDTH})"),
        });
    }
}

/// R4: lines whose first word looks error-like must start with
/// `Error: `. Heuristic: case-insensitive first word equals `error`,
/// `error:`, or starts with `error` and is at most 7 characters.
fn check_r4_error_prefix(line: &str, violations: &mut Vec<Violation>) {
    if let Some(first_word) = line.split_whitespace().next() {
        let lower = first_word.to_lowercase();
        let looks_like_error = lower == "error"
            || lower == "error:"
            || (lower.starts_with("error") && lower.len() <= 7);
        if looks_like_error && !line.starts_with("Error: ") {
            violations.push(Violation {
                rule: Rule::ErrorPrefix,
                line: 0,
                message: format!(
                    "line looks like an error report but does not start with \"Error: \" (first word: {first_word:?})"
                ),
            });
        }
    }
}

/// R5: same shape as R4, for warning lines. First word looking like
/// `warning` must start with `Warning: `.
fn check_r5_warning_prefix(line: &str, violations: &mut Vec<Violation>) {
    if let Some(first_word) = line.split_whitespace().next() {
        let lower = first_word.to_lowercase();
        let looks_like_warning = lower == "warning"
            || lower == "warning:"
            || (lower.starts_with("warning") && lower.len() <= 9);
        if looks_like_warning && !line.starts_with("Warning: ") {
            violations.push(Violation {
                rule: Rule::WarningPrefix,
                line: 0,
                message: format!(
                    "line looks like a warning but does not start with \"Warning: \" (first word: {first_word:?})"
                ),
            });
        }
    }
}

/// R9: reject `: true` and `: false` as standalone tokens. This is
/// the common `{bool}` format mistake.
fn check_r9_boolean_words(line: &str, violations: &mut Vec<Violation>) {
    for bad in [": true", ": false"] {
        if let Some(offset) = line.find(bad) {
            let next = line.as_bytes().get(offset + bad.len());
            let is_standalone = next.is_none_or(|&b| !b.is_ascii_alphanumeric());
            if is_standalone {
                violations.push(Violation {
                    rule: Rule::BooleanWords,
                    line: 0,
                    message: format!(
                        "boolean literal {bad:?} at offset {offset} - use on/off instead"
                    ),
                });
            }
        }
    }
}

/// R12: reject shorthand unit tokens (MHz, Hz, dB, ...) when they
/// appear as standalone tokens bounded by non-alphanumerics. `Hz` as
/// a substring of `hertz` is not flagged because the neighbouring
/// characters are alphabetic.
fn check_r12_units(line: &str, violations: &mut Vec<Violation>) {
    let bytes = line.as_bytes();
    for unit in BAD_UNITS {
        let mut search_start = 0;
        while let Some(rel_offset) = line.get(search_start..).and_then(|text| text.find(unit)) {
            let offset = search_start + rel_offset;
            search_start = offset + unit.len();

            let prev = offset
                .checked_sub(1)
                .and_then(|index| bytes.get(index))
                .copied()
                .unwrap_or(b' ');
            let next = bytes.get(offset + unit.len()).copied().unwrap_or(b' ');

            let prev_ok = !prev.is_ascii_alphanumeric();
            let next_ok = !next.is_ascii_alphanumeric();

            if prev_ok && next_ok {
                violations.push(Violation {
                    rule: Rule::UnitsSpelledOut,
                    line: 0,
                    message: format!("shorthand unit {unit:?} at offset {offset} - spell it out"),
                });
                break;
            }
        }
    }
}

/// R8: lines starting with `Band A ` or `Band B ` must contain `: `.
///
/// The rule is narrowed so natural verb-phrase sentences (e.g.
/// `Band A tuned to 146.52 megahertz`, `Band A mode set to FM`,
/// `Band A recalled channel 5`) are not flagged. R8 only fires on
/// lines that look like `Band X <noun> <value>` - the label-shape
/// pattern - without any intervening verb.
fn check_r8_label_colon(line: &str, violations: &mut Vec<Violation>) {
    /// Past-tense verbs that can appear directly after `Band X `.
    /// `Band A tuned to X`, `Band A stepped up to X`, `Band A recalled
    /// channel N` - these are sentences, not labels.
    const DIRECT_VERBS: &[&str] = &["tuned", "stepped", "recalled"];
    /// Phrases that follow a label noun to form a verb phrase:
    /// `Band A mode set to FM`, `Band A squelch set to 5`. If the
    /// substring after the prefix contains " set to " the whole line
    /// counts as a verb phrase.
    const VERB_PHRASES: &[&str] = &[" set to "];
    for prefix in ["Band A ", "Band B "] {
        if !line.starts_with(prefix) || line.contains(": ") {
            continue;
        }
        let rest = line.get(prefix.len()..).unwrap_or_default();
        // Check for direct past-tense verbs (`tuned`, `stepped`).
        let first = rest.split_whitespace().next().unwrap_or("");
        if DIRECT_VERBS.contains(&first) {
            continue;
        }
        // Check for `... set to ...` verb phrases.
        if VERB_PHRASES.iter().any(|p| rest.contains(p)) {
            continue;
        }
        violations.push(Violation {
            rule: Rule::LabelColonValue,
            line: 0,
            message: format!("line starts with {prefix:?} but has no colon separator"),
        });
        break;
    }
}

/// Check one line against every rule for which
/// [`is_line_level`](Rule::is_line_level) is true.
///
/// Five of them concern the meaning of a line, and only usual mistakes are
/// recognized: R4 and R5 look at the first word, R8 at lines that begin with
/// `Band A ` or `Band B `, R9 at `: true` and `: false`, and R12 at the units
/// `Hz`, `kHz`, `MHz`, `GHz`, `mW`, `kW` and `dB`.
///
/// ```
/// use cli_console::accessibility::{Rule, check_line};
/// let error = check_line("Band A frequency: 146.52 MHz");
/// assert!(matches!(error, Err(ref error) if error.violations().iter()
///     .any(|violation| violation.rule == Rule::UnitsSpelledOut)));
/// assert!(check_line("Band A frequency: 146.52 megahertz").is_ok());
/// ```
///
/// # Errors
///
/// Returns every violation of the line, all with line number zero. A line with
/// an escape character breaks only R3, whatever else is in it.
pub fn check_line(line: &str) -> Result<(), CheckError> {
    let mut violations = Vec::new();

    // R3 must run first and short-circuit: ESC would otherwise also
    // trip R1, and the duplicate pair would be confusing.
    if check_r3_no_ansi(line, &mut violations) {
        return Err(CheckError { violations });
    }

    check_r1_ascii(line, &mut violations);
    check_r2_line_length(line, &mut violations);
    check_r4_error_prefix(line, &mut violations);
    check_r5_warning_prefix(line, &mut violations);
    check_r9_boolean_words(line, &mut violations);
    check_r12_units(line, &mut violations);
    check_r8_label_colon(line, &mut violations);

    if violations.is_empty() {
        Ok(())
    } else {
        Err(CheckError { violations })
    }
}

/// Check each line of a text like [`check_line`].
///
/// One line end at the end of the text is not an empty line of its own.
///
/// ```
/// use cli_console::Layout;
/// use cli_console::accessibility::check_output;
/// let lines = Layout::Ascii.render("Station: \u{c9}ire\nBand: A", None);
/// check_output(&lines.join("\n"))?;
/// # Ok::<(), cli_console::accessibility::CheckError>(())
/// ```
///
/// # Errors
///
/// Returns every violation in the text.
pub fn check_output(output: &str) -> Result<(), CheckError> {
    let mut violations = Vec::new();
    // Strip a single trailing `\n` so we don't see the phantom empty
    // string that `split` produces for newline-terminated inputs.
    // Intentional blank lines in the middle of the output are still
    // checked normally.
    let trimmed = output.strip_suffix('\n').unwrap_or(output);
    for (line_no, line) in trimmed.split('\n').enumerate() {
        if let Err(CheckError { violations: mut v }) = check_line(line) {
            for violation in &mut v {
                violation.line = line_no;
            }
            violations.append(&mut v);
        }
    }
    if violations.is_empty() {
        Ok(())
    } else {
        Err(CheckError { violations })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: [Rule; 14] = [
        Rule::AsciiOnly,
        Rule::LineLength,
        Rule::NoAnsi,
        Rule::ErrorPrefix,
        Rule::WarningPrefix,
        Rule::ConfirmOnSet,
        Rule::ListCountSummary,
        Rule::LabelColonValue,
        Rule::BooleanWords,
        Rule::NoNakedPrint,
        Rule::NoCursorMoves,
        Rule::UnitsSpelledOut,
        Rule::NoAdHocTimestamps,
        Rule::StdoutStderrSeparation,
    ];

    fn violations(result: Result<(), CheckError>) -> Vec<Violation> {
        result
            .err()
            .map_or_else(Vec::new, CheckError::into_violations)
    }

    #[test]
    fn a_frequency_has_the_digits_that_it_needs() {
        for (hertz, text) in [
            (0, "0.0 megahertz"),
            (1, "0.000001 megahertz"),
            (100_000, "0.1 megahertz"),
            (14_075_000, "14.075 megahertz"),
            (146_000_000, "146.0 megahertz"),
            (146_520_000, "146.52 megahertz"),
            (146_520_001, "146.520001 megahertz"),
            (u32::MAX, "4294.967295 megahertz"),
        ] {
            assert_eq!(megahertz(hertz), text, "{hertz} hertz");
            assert!(check_line(text).is_ok(), "{text} follows the rules");
        }
    }

    #[test]
    fn eight_of_fourteen_rules_need_nothing_but_text() {
        for (number, rule) in (1..).zip(RULES) {
            assert_eq!(rule.id(), format!("R{number}"), "{rule:?}");
        }
        let line_level = RULES.iter().filter(|rule| rule.is_line_level());
        assert_eq!(line_level.count(), 8, "the module names this number");
    }

    #[test]
    fn a_line_that_follows_the_rules_passes() {
        let widest = "a".repeat(80);
        for line in [
            "",
            "Band A frequency: 146.52 megahertz",
            "Band A power: high, 5 watts",
            "Band A tuned to 146.52 megahertz",
            "Band B mode set to FM",
            "Radio model: TH-D75",
            "Reading radio status, please wait.",
            "Error: invalid frequency",
            "Error: something went wrong",
            "Total errors found: 0",
            "Warning: authentication failed",
            "Key lock: on",
            "Bluetooth: off",
            "The truth is simple",
            "Frequency in hertz",
            widest.as_str(),
        ] {
            assert_eq!(violations(check_line(line)), [], "{line:?}");
        }
    }

    #[test]
    fn a_line_breaks_one_rule_and_no_other() {
        let too_wide = "a".repeat(81);
        for (line, rule) in [
            ("Forwarding RF \u{2192} internet", Rule::AsciiOnly),
            ("stopped \u{2014} good", Rule::AsciiOnly),
            ("RF \u{2194} internet", Rule::AsciiOnly),
            ("Band\tA", Rule::AsciiOnly),
            ("partial\rline", Rule::AsciiOnly),
            ("foo\0bar", Rule::AsciiOnly),
            (too_wide.as_str(), Rule::LineLength),
            ("\u{1b}[31mError\u{1b}[0m", Rule::NoAnsi),
            ("\u{1b}[2J", Rule::NoAnsi),
            ("error: bad thing happened", Rule::ErrorPrefix),
            ("Error invalid frequency", Rule::ErrorPrefix),
            ("warning: authentication failed", Rule::WarningPrefix),
            ("Warning authentication failed", Rule::WarningPrefix),
            ("Band A frequency 146.52 megahertz", Rule::LabelColonValue),
            ("Key lock: true", Rule::BooleanWords),
            ("Bluetooth: false", Rule::BooleanWords),
            ("146.52 MHz", Rule::UnitsSpelledOut),
            ("step 25 kHz", Rule::UnitsSpelledOut),
            ("signal -110 dB", Rule::UnitsSpelledOut),
        ] {
            let broken: Vec<_> = violations(check_line(line))
                .iter()
                .map(|violation| violation.rule)
                .collect();
            assert_eq!(broken, [rule], "{line:?}");
        }
    }

    #[test]
    fn a_violation_names_its_rule_and_its_place() {
        for (text, report) in [
            (
                "first\nhi \u{2192} there".to_owned(),
                "R1 ASCII only: line 1: byte 0xE2 at offset 3",
            ),
            (
                "a".repeat(83),
                "R2 line under 80 chars: line 0: 83 characters (max 80)",
            ),
        ] {
            let reports: Vec<_> = violations(check_output(&text))
                .iter()
                .map(ToString::to_string)
                .collect();
            assert_eq!(reports, [report], "{text:?}");
        }
    }

    #[test]
    fn every_line_of_a_text_is_checked() {
        for (text, lines) in [
            ("", &[][..]),
            ("first line\n\nthird line\n", &[]),
            ("a\n\n", &[]),
            ("146.52 MHz\nBand: A\nstep 25 kHz", &[0, 2]),
        ] {
            let broken: Vec<_> = violations(check_output(text))
                .iter()
                .map(|violation| violation.line)
                .collect();
            assert_eq!(broken, lines, "{text:?}");
        }
    }
}
