//! Paragraphs of Markdown.

/// What a line is to the paragraph around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line<'a> {
    Blank,
    /// The fence of a code block: its character and how many there are.
    Fence(char, usize),
    /// A heading, a table row, a link definition, a rule, HTML, or anything in
    /// a quotation that is no plain text.
    Fixed,
    /// A list item whose text begins after this many bytes.
    Item(usize),
    /// A quotation with this in front of its text.
    Quote(&'a str),
    Text,
}

/// Fill the paragraphs that have a line wider than `width` columns.
///
/// Returns all lines, and the numbers of those that were too wide and could be
/// broken, counted from 1. Tables, headings, code, link definitions, HTML, hard
/// line breaks and text in columns stay as they are. A word, a link or a code
/// span that is wider than a line gets a line of its own.
pub(super) fn wrap(lines: &[&str], width: usize) -> (Vec<String>, Vec<usize>) {
    let mut result = Vec::with_capacity(lines.len());
    let mut long_lines = Vec::new();
    let mut blocks = Blocks::default();
    let mut index = 0;
    while let Some(&line) = lines.get(index) {
        let Some(kind) = blocks.paragraph(line) else {
            result.push(line.to_owned());
            index += 1;
            continue;
        };
        let length = paragraph_length(lines.get(index..).unwrap_or_default(), kind);
        let paragraph = lines.get(index..index + length).unwrap_or_default();
        let is_long = |line: &str| line.trim_end().chars().count() > width;
        let content = Paragraph::new(paragraph, kind);
        let filled = content.fill(width);
        if paragraph.iter().any(|line| is_long(line)) && !content.has_layout && filled != paragraph
        {
            long_lines.extend(
                (index + 1..)
                    .zip(paragraph)
                    .filter(|(_, line)| is_long(line))
                    .map(|(number, _)| number),
            );
            result.extend(filled);
        } else {
            result.extend(paragraph.iter().map(|line| (*line).to_owned()));
        }
        index += length;
    }
    (result, long_lines)
}

/// The lines that are not in a code block, with their numbers counted from 1.
pub(super) fn outside_code<'a>(lines: &'a [&'a str]) -> impl Iterator<Item = (usize, &'a str)> {
    let mut blocks = Blocks::default();
    (1..).zip(lines.iter().copied()).filter(move |(_, line)| {
        let _kind = blocks.paragraph(line);
        blocks.fence.is_none()
    })
}

/// `line` without its code spans.
pub(super) fn without_code(line: &str) -> String {
    pieces(line)
        .filter(|piece| !piece.starts_with('`'))
        .collect()
}

/// Which block of Markdown a line stands in.
#[derive(Debug, Default)]
struct Blocks {
    fence: Option<(char, usize)>,
    in_list: bool,
    /// After an empty line, or in a code block that is indented.
    after_blank: bool,
    is_started: bool,
}

impl Blocks {
    /// The kind of `line` when a paragraph begins with it, otherwise `None`.
    fn paragraph<'a>(&mut self, line: &'a str) -> Option<Line<'a>> {
        let kind = Line::of(line);
        let at_start = !std::mem::replace(&mut self.is_started, true);
        if let Some((open, least)) = self.fence {
            let is_end = line.trim().chars().all(|character| character == open)
                && matches!(kind, Line::Fence(_, count) if count >= least);
            if is_end {
                self.fence = None;
            }
            return None;
        }
        if kind == Line::Blank {
            self.after_blank = true;
            return None;
        }
        let is_indented = line.starts_with("    ") || line.starts_with('\t');
        if is_indented && (self.after_blank || at_start) && !self.in_list {
            return None;
        }
        self.after_blank = false;
        let is_item = matches!(kind, Line::Item(_));
        self.in_list = is_item || (self.in_list && line.starts_with(' '));
        match kind {
            Line::Fence(character, count) => {
                self.fence = Some((character, count));
                None
            }
            Line::Fixed => None,
            _ => Some(kind),
        }
    }
}

impl<'a> Line<'a> {
    fn of(line: &'a str) -> Self {
        let text = line.trim_start();
        let indentation = line.len() - text.len();
        if text.is_empty() {
            return Self::Blank;
        }
        if let Some((character, count)) = fence(text) {
            return Self::Fence(character, count);
        }
        if is_fixed(text) {
            return Self::Fixed;
        }
        if let Some(marker) = list_marker(text) {
            // A code block can begin in the line of an item.
            return match fence(text.get(marker..).unwrap_or_default()) {
                Some((character, count)) => Self::Fence(character, count),
                None => Self::Item(indentation + marker),
            };
        }
        if text.starts_with('>') {
            let quoted = line.trim_start_matches(['>', ' ']);
            let prefix = line.get(..line.len() - quoted.len()).unwrap_or_default();
            // `[!NOTE]` and its like need a line of their own.
            return if Self::of(quoted) == Self::Text && !quoted.starts_with("[!") {
                Self::Quote(prefix)
            } else {
                Self::Fixed
            };
        }
        Self::Text
    }
}

/// The character and the length of the fence at the start of `text`.
fn fence(text: &str) -> Option<(char, usize)> {
    ['`', '~']
        .into_iter()
        .map(|mark| {
            (
                mark,
                text.chars().take_while(|found| *found == mark).count(),
            )
        })
        .find(|(mark, count)| {
            // Three backticks can also begin a code span.
            let info = text.get(*count..).unwrap_or_default();
            *count >= 3 && !(*mark == '`' && info.contains('`'))
        })
}

/// Whether a line keeps its own place: a heading, a table row, a rule, a link
/// definition, or a line of HTML.
fn is_fixed(text: &str) -> bool {
    let text = text.trim_end();
    let after_hashes = text.trim_start_matches('#');
    let is_heading = (1..=6).contains(&(text.len() - after_hashes.len()))
        && (after_hashes.is_empty() || after_hashes.starts_with(' '));
    let is_rule = text.len() >= 3
        && ['-', '*', '_', '=']
            .into_iter()
            .any(|mark| text.chars().all(|character| character == mark));
    let is_definition = text
        .strip_prefix('[')
        .and_then(|name| name.split_once(']'))
        .is_some_and(|(_, rest)| rest.starts_with(':'));
    // A heading in a comment, such as `--- Reading ---`.
    let is_banner = ["--", "==", "\u{2500}\u{2500}"]
        .into_iter()
        .any(|mark| text.starts_with(mark) && text.ends_with(mark));
    let is_html = text.starts_with("<!--")
        || (text.ends_with('>')
            && !text.contains("://")
            && text
                .strip_prefix('<')
                .map(|tag| tag.trim_start_matches('/'))
                .is_some_and(|tag| tag.starts_with(|first: char| first.is_ascii_alphabetic())));
    is_heading || is_rule || is_definition || is_banner || is_html || text.starts_with('|')
}

/// How many bytes the marker of a list item and the spaces after it take.
fn list_marker(text: &str) -> Option<usize> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let end = match (digits, text.as_bytes().get(digits)?) {
        (0, b'-' | b'*' | b'+') => 1,
        (1..=9, b'.' | b')') => digits + 1,
        _ => return None,
    };
    let rest = text.get(end..)?;
    let spaces = rest.len() - rest.trim_start_matches(' ').len();
    (spaces > 0 && spaces < rest.len()).then_some(end + spaces)
}

/// How many of `lines` belong to the paragraph that begins with the first.
fn paragraph_length(lines: &[&str], first: Line<'_>) -> usize {
    let mut length = 1;
    for pair in lines.windows(2) {
        let [before, line] = pair else { break };
        let is_broken = before.ends_with("  ") || before.ends_with('\\');
        let goes_on = match Line::of(line) {
            Line::Text => !matches!(first, Line::Quote(_)),
            quote @ Line::Quote(_) => quote == first,
            _ => false,
        };
        if is_broken || !goes_on {
            break;
        }
        length += 1;
    }
    length
}

/// The words of a paragraph and what stands in front of its lines.
struct Paragraph {
    first: String,
    rest: String,
    words: Vec<String>,
    /// The spaces that break the line after the paragraph.
    ending: &'static str,
    /// Whether somebody laid the lines out by hand: one is indented deeper than
    /// the one before it, or a line has columns.
    has_layout: bool,
}

impl Paragraph {
    fn new(lines: &[&str], kind: Line<'_>) -> Self {
        let start = lines.first().copied().unwrap_or_default();
        let indentation = |line: &str| line.len() - line.trim_start().len();
        let prefix = match kind {
            Line::Item(text) => text,
            Line::Quote(prefix) => prefix.len(),
            _ => indentation(start),
        };
        let first = start.get(..prefix).unwrap_or_default().to_owned();
        let rest = match kind {
            Line::Item(_) => " ".repeat(prefix),
            _ => first.clone(),
        };
        let texts: Vec<&str> = lines
            .iter()
            .enumerate()
            .map(|(index, line)| match kind {
                Line::Quote(prefix) => line.strip_prefix(prefix).unwrap_or(line),
                _ if index == 0 => line.get(prefix..).unwrap_or_default(),
                _ => line,
            })
            .map(str::trim)
            .collect();
        let own_line = usize::from(matches!(kind, Line::Item(_)));
        let is_even = lines
            .iter()
            .skip(own_line)
            .is_sorted_by_key(|line| std::cmp::Reverse(indentation(line)));
        Self {
            first,
            rest,
            // A code span can go on in the next line.
            words: words(&texts.join(" ")),
            ending: match lines.last() {
                Some(line) if line.ends_with("  ") => "  ",
                _ => "",
            },
            has_layout: !is_even || texts.iter().any(|text| has_columns(text)),
        }
    }

    fn fill(&self, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = self.first.clone();
        let mut columns = line.chars().count();
        let mut words = self.words.iter().peekable();
        if let Some(word) = words.next() {
            line.push_str(word);
            columns += word.chars().count();
        }
        while let Some(word) = words.next() {
            let length = word.chars().count();
            // What would begin a list or a heading stays behind another word.
            let marker = words
                .peek()
                .filter(|next| is_marker(next) && !is_marker(word))
                .map_or(0, |next| 1 + next.chars().count());
            if is_marker(word) || columns + 1 + length + marker <= width {
                line.push(' ');
                line.push_str(word);
                columns += 1 + length;
            } else {
                lines.push(std::mem::replace(&mut line, format!("{}{word}", self.rest)));
                columns = self.rest.chars().count() + length;
            }
        }
        line.push_str(self.ending);
        lines.push(line);
        lines
    }
}

/// Whether `word` at the start of a line would begin something else than text.
fn is_marker(word: &str) -> bool {
    let digits = word.bytes().take_while(u8::is_ascii_digit).count();
    let only = |mark: char| word.chars().all(|character| character == mark);
    matches!(word, "*" | "+")
        || (digits > 0 && matches!(word.get(digits..), Some("." | ")")))
        || word.starts_with(['|', '>'])
        || only('#')
        || only('-')
        || only('=')
}

/// Whether spaces divide `line` into columns. Two spaces after a sentence do
/// not.
fn has_columns(line: &str) -> bool {
    let mut before = "";
    pieces(line).any(|piece| {
        let is_gap = piece.len() > 1 && is_space(piece) && !before.ends_with(['.', '!', '?', ':']);
        before = piece;
        is_gap
    })
}

/// The words of `text`, with a link or a code span as a part of one word.
fn words(text: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    for piece in pieces(text) {
        if is_space(piece) {
            words.push(String::new());
        } else if let Some(word) = words.last_mut() {
            word.push_str(piece);
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

fn is_space(piece: &str) -> bool {
    piece.starts_with([' ', '\t'])
}

/// The runs of spaces, the links, the code spans and the other characters of
/// `text`.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let length = match first {
            ' ' | '\t' => rest.len() - rest.trim_start_matches([' ', '\t']).len(),
            '`' => code_span(rest),
            '[' => link(rest),
            _ => first.len_utf8(),
        };
        let (piece, after) = rest.split_at(length);
        rest = after;
        Some(piece)
    })
}

/// The length of the link at the start of `text`, `[words](target)`, or of its
/// bracket when it is none.
fn link(text: &str) -> usize {
    let mut open = 0_usize;
    let mut at = 0;
    while let Some(rest) = text.get(at..)
        && let Some(first) = rest.chars().next()
    {
        match first {
            '`' => {
                at += code_span(rest);
                continue;
            }
            '[' => open += 1,
            ']' if open > 1 => open -= 1,
            ']' => {
                let target = rest.strip_prefix("](").unwrap_or_default();
                let length = target.find([')', ' ', '\t']).unwrap_or_default();
                let is_link = target.get(length..).is_some_and(|end| end.starts_with(')'));
                return if is_link { at + 2 + length + 1 } else { 1 };
            }
            _ => {}
        }
        at += first.len_utf8();
    }
    1
}

/// The length of the code span at the start of `text`, or of its backticks when
/// nothing ends it.
fn code_span(text: &str) -> usize {
    let ticks = |text: &str| text.bytes().take_while(|byte| *byte == b'`').count();
    let open = ticks(text);
    let mut at = open;
    while let Some(found) = text.get(at..).and_then(|rest| rest.find('`')) {
        at += found;
        let count = ticks(text.get(at..).unwrap_or_default());
        at += count;
        if count == open {
            return at;
        }
    }
    open
}
