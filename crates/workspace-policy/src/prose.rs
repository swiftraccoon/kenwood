//! Rules for prose: how wide a line is, how long a document is, no em dashes,
//! and no links that lead nowhere.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::PolicyResult;
use crate::config::Policy;

mod comments;
mod links;
mod markdown;
#[cfg(test)]
mod tests;

/// The widest line of prose in columns. In Rust, the indentation of a comment
/// does not count.
const WIDTH: usize = 80;

/// The longest Markdown file in lines.
const MAX_DOCUMENT_LINES: usize = 500;

const EM_DASH: char = '\u{2014}';

/// What a line can break.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    Width,
    Length,
    NoEmDash,
    Link,
}

impl Rule {
    const fn finding(self) -> &'static str {
        match self {
            Self::Width => "wider than 80 columns",
            Self::Length => "a Markdown file has at most 500 lines",
            Self::NoEmDash => "em dash (U+2014)",
            Self::Link => "a link to a file or a heading that does not exist",
        }
    }

    const fn advice(self) -> &'static str {
        match self {
            Self::Width => {
                "`cargo run -p workspace-policy -- wrap` breaks the lines that are too wide."
            }
            Self::Length => {
                "Move details of a long document to the rustdoc of their item or to another file."
            }
            Self::NoEmDash => {
                "Replace an em dash by a semicolon, a colon, commas or parentheses, or reword."
            }
            Self::Link => "A link leads to a file that Git does not ignore, or to a heading in it.",
        }
    }
}

/// Check the text files in `paths`, or all of the project when there are none,
/// and return how many there are.
///
/// # Errors
///
/// Names each line that breaks a [`Rule`]. A line of Markdown or of a Rust
/// comment is too wide only if [`wrap`] can break it. Git must be able to list
/// the files.
pub(crate) fn check(root: &Path, policy: &Policy, paths: &[PathBuf]) -> PolicyResult<usize> {
    let files = links::Files::new(root, &files(root, &[])?);
    let texts = texts(root, policy, paths)?;
    let mut lines = Vec::new();
    let mut broken = BTreeSet::new();
    for (path, source) in &texts {
        for (line, rule) in findings(path, source, &files) {
            lines.push(format!("{}:{line}: {}", path.display(), rule.finding()));
            let _is_new = broken.insert(rule);
        }
    }
    if lines.is_empty() {
        return Ok(texts.len());
    }
    let count = lines.len();
    lines.extend(broken.iter().map(|rule| rule.advice().to_owned()));
    Err(format!("{count} findings in the prose\n{}", lines.join("\n")).into())
}

/// Break the lines that are too wide in `paths`, or in all files when there are
/// none, and return the files that changed.
///
/// A paragraph changes only when one of its lines is too wide, and only where
/// its lines end.
///
/// # Errors
///
/// Returns an error when Git cannot list the files or a file cannot be read or
/// written.
pub(crate) fn wrap(root: &Path, policy: &Policy, paths: &[PathBuf]) -> PolicyResult<Vec<PathBuf>> {
    let mut changed = Vec::new();
    for (path, source) in texts(root, policy, paths)? {
        let wrapped = Wrapped::new(&path, &source);
        if !wrapped.long_lines.is_empty() {
            fs::write(root.join(&path), wrapped.text)?;
            changed.push(path);
        }
    }
    Ok(changed)
}

/// The files in `paths` that Git tracks or would add, or all when there are no
/// paths.
fn files(root: &Path, paths: &[PathBuf]) -> PolicyResult<Vec<PathBuf>> {
    if let Some(missing) = paths.iter().find(|path| !root.join(path).exists()) {
        return Err(format!("{} does not exist", missing.display()).into());
    }
    let listing = Command::new("git")
        .args([
            "--literal-pathspecs",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
        ])
        .args(paths)
        .current_dir(root)
        .output()?;
    if !listing.status.success() {
        return Err(format!(
            "git cannot list the files of {}: {}",
            root.display(),
            String::from_utf8_lossy(&listing.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8(listing.stdout)?
        .split_terminator('\0')
        .map(PathBuf::from)
        // Git still lists a file that was deleted in the working tree.
        .filter(|path| root.join(path).is_file())
        .collect())
}

/// The text files in `paths`, or all when there are no paths, without the
/// generated ones.
fn texts(root: &Path, policy: &Policy, paths: &[PathBuf]) -> PolicyResult<Vec<(PathBuf, String)>> {
    let mut texts = Vec::new();
    for path in files(root, paths)? {
        if policy.generated.iter().any(|made| path.starts_with(made)) {
            continue;
        }
        // Pictures, recordings and memory images are no texts.
        if let Ok(source) = String::from_utf8(fs::read(root.join(&path))?) {
            texts.push((path, source));
        }
    }
    Ok(texts)
}

/// The lines of a file that break a rule, counted from 1.
fn findings(path: &Path, source: &str, files: &links::Files<'_>) -> BTreeSet<(usize, Rule)> {
    let dashes = (1..)
        .zip(source.lines())
        .filter(|(_, line)| line.contains(EM_DASH))
        .map(|(number, _)| (number, Rule::NoEmDash));
    let mut findings: BTreeSet<_> = Wrapped::new(path, source)
        .long_lines
        .into_iter()
        .map(|number| (number, Rule::Width))
        .chain(dashes)
        .collect();
    if has_extension(path, "md") {
        if source.lines().count() > MAX_DOCUMENT_LINES {
            let _is_new = findings.insert((MAX_DOCUMENT_LINES + 1, Rule::Length));
        }
        let broken = files.broken_links(path, source);
        findings.extend(broken.into_iter().map(|number| (number, Rule::Link)));
    }
    findings
}

/// A text with its long paragraphs filled again.
#[derive(Debug, PartialEq, Eq)]
struct Wrapped {
    text: String,
    /// The numbers of the lines that were too wide, counted from 1.
    long_lines: Vec<usize>,
}

impl Wrapped {
    /// Wrap Markdown and the comments of Rust. Other files stay as they are.
    fn new(path: &Path, source: &str) -> Self {
        let lines: Vec<&str> = source.lines().collect();
        let (filled, long_lines) = if has_extension(path, "md") {
            markdown::wrap(&lines, WIDTH)
        } else if has_extension(path, "rs") {
            comments::wrap(source, &lines)
        } else {
            return Self {
                text: source.to_owned(),
                long_lines: Vec::new(),
            };
        };
        let ending = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut text = filled.join(ending);
        if source.ends_with('\n') {
            text.push_str(ending);
        }
        Self { text, long_lines }
    }
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|found| found == extension)
}
