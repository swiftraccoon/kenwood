//! Comments of Rust that have a line of their own.

use super::{WIDTH, markdown};

/// The widest line of Rust, as `rustfmt.toml` has it.
const MAX_LINE_WIDTH: usize = 100;

/// Fill the paragraphs of comments that have a line wider than [`WIDTH`]
/// columns, without the indentation, or that end after [`MAX_LINE_WIDTH`].
///
/// `lines` are the lines of `source`. Returns all lines, and the numbers of
/// those that were too wide and could be broken, counted from 1. Text in
/// strings and in block comments stays as it is.
pub(super) fn wrap(source: &str, lines: &[&str]) -> (Vec<String>, Vec<usize>) {
    let in_code = lines_in_code(source);
    let comments: Vec<_> = lines
        .iter()
        .zip(in_code)
        .map(|(line, in_code)| in_code.then(|| Comment::of(line)).flatten())
        .collect();
    let mut result = Vec::with_capacity(lines.len());
    let mut long_lines = Vec::new();
    let mut index = 0;
    while let Some(line) = lines.get(index) {
        let Some(Some(first)) = comments.get(index) else {
            result.push((*line).to_owned());
            index += 1;
            continue;
        };
        let block: Vec<_> = comments
            .iter()
            .skip(index)
            .map_while(Option::as_ref)
            .take_while(|comment| comment.has_place_of(first))
            .map(|comment| comment.text)
            .collect();
        let width = WIDTH.min(MAX_LINE_WIDTH.saturating_sub(first.indentation.len()));
        let (filled, too_long) = markdown::wrap(&block, width - first.sigil.len() - 1);
        result.extend(filled.iter().map(|text| first.with(text)));
        long_lines.extend(too_long.iter().map(|line| index + line));
        index += block.len();
    }
    (result, long_lines)
}

/// A line that is only a comment.
#[derive(Debug)]
struct Comment<'a> {
    indentation: &'a str,
    sigil: &'a str,
    text: &'a str,
}

impl<'a> Comment<'a> {
    /// The comment that `line` is, unless its text follows the slashes
    /// without a space.
    fn of(line: &'a str) -> Option<Self> {
        let start = line.trim_start();
        let slashes = start.bytes().take_while(|byte| *byte == b'/').count();
        let length = match slashes {
            2 if start.starts_with("//!") => 3,
            2 | 3 => slashes,
            _ => return None,
        };
        let (sigil, rest) = start.split_at_checked(length)?;
        let text = match rest.strip_prefix(' ') {
            Some(text) => text,
            None if rest.is_empty() => rest,
            None => return None,
        };
        Some(Self {
            indentation: line.get(..line.len() - start.len())?,
            sigil,
            text,
        })
    }

    fn has_place_of(&self, other: &Self) -> bool {
        self.indentation == other.indentation && self.sigil == other.sigil
    }

    /// A line of this kind with another text.
    fn with(&self, text: &str) -> String {
        let space = if text.is_empty() { "" } else { " " };
        format!("{}{}{space}{text}", self.indentation, self.sigil)
    }
}

/// What the end of a line stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Code,
    LineComment,
    /// How many block comments are open.
    BlockComment(usize),
    Text,
    /// How many `#` end the raw string.
    RawText(usize),
}

/// For each line of `source`, whether it begins in code, not in a string or a
/// block comment.
fn lines_in_code(source: &str) -> Vec<bool> {
    let bytes = source.as_bytes();
    let mut state = State::Code;
    let mut result = vec![true];
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let rest = bytes.get(index..).unwrap_or_default();
        let before = index
            .checked_sub(1)
            .and_then(|before| bytes.get(before).copied());
        let (next, length) = state.after(rest, before);
        state = next;
        index += length;
        if byte == b'\n' {
            result.push(state == State::Code);
        }
    }
    result
}

impl State {
    /// The state behind the next piece of `rest`, and the length of the piece.
    /// `before` is the byte in front of it. A line feed is always a piece.
    fn after(self, rest: &[u8], before: Option<u8>) -> (Self, usize) {
        match self {
            Self::Code => Self::after_code(rest, before),
            Self::LineComment if rest.starts_with(b"\n") => (Self::Code, 1),
            Self::BlockComment(depth) if rest.starts_with(b"/*") => {
                (Self::BlockComment(depth + 1), 2)
            }
            Self::BlockComment(1) if rest.starts_with(b"*/") => (Self::Code, 2),
            Self::BlockComment(depth) if rest.starts_with(b"*/") => {
                (Self::BlockComment(depth - 1), 2)
            }
            // A line feed after a backslash still ends a line.
            Self::Text if rest.starts_with(b"\\") && !rest.starts_with(b"\\\n") => (self, 2),
            Self::Text if rest.starts_with(b"\"") => (Self::Code, 1),
            Self::RawText(hashes) if rest.starts_with(b"\"") && hashes_after(rest) >= hashes => {
                (Self::Code, 1 + hashes)
            }
            _ => (self, 1),
        }
    }

    fn after_code(rest: &[u8], before: Option<u8>) -> (Self, usize) {
        let in_name = before.is_some_and(|byte| byte == b'_' || byte.is_ascii_alphanumeric());
        match rest {
            [b'/', b'/', ..] => (Self::LineComment, 2),
            [b'/', b'*', ..] => (Self::BlockComment(1), 2),
            [b'"', ..] => (Self::Text, 1),
            [b'r', ..] if !in_name || matches!(before, Some(b'b' | b'c')) => {
                let hashes = hashes_after(rest);
                if rest.get(1 + hashes) == Some(&b'"') {
                    (Self::RawText(hashes), 2 + hashes)
                } else {
                    (Self::Code, 1)
                }
            }
            // A character: '"', '\'' or '\u{22}'. A lifetime has no end quote.
            [b'\'', b'\\', _, tail @ ..] => {
                let end = tail.iter().position(|byte| matches!(byte, b'\'' | b'\n'));
                (Self::Code, 3 + end.map_or(0, |end| end + 1))
            }
            [b'\'', b'"', b'\'', ..] => (Self::Code, 3),
            _ => (Self::Code, 1),
        }
    }
}

/// How many `#` follow the first byte.
fn hashes_after(rest: &[u8]) -> usize {
    rest.iter()
        .skip(1)
        .take_while(|byte| **byte == b'#')
        .count()
}
