//! Texts that must not be published, and where a commit has them.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use super::{Commit, SHOW};
use crate::{PolicyResult, git};

/// Git's setting for the file with the private texts.
const SETTING: &str = "policy.private";

/// The fewest bytes of a private text. A shorter one stands in many words.
const FEWEST_BYTES: usize = 4;

/// The fewest digits of a key. Shorter hexadecimal texts are looked for only as
/// they are, because they stand in many lists of numbers.
const KEY_DIGITS: usize = 16;

/// The private texts of a file, in small letters, and the lines where they
/// stand in it. A finding tells the line, never the text.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PrivateTexts {
    /// By their first bytes, so that a search goes through a commit once,
    /// however many texts there are.
    by_start: HashMap<[u8; FEWEST_BYTES], Vec<(usize, String)>>,
}

impl PrivateTexts {
    /// Read the texts of `file`, or of the file that Git's setting names.
    /// Without either there are none to look for.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read, has no text in it, or has
    /// one with fewer than [`FEWEST_BYTES`].
    pub(super) fn read(root: &Path, file: Option<&Path>) -> PolicyResult<Option<Self>> {
        let file = match file {
            Some(file) => file.to_owned(),
            None => match setting(root)? {
                Some(file) => file,
                None => return Ok(None),
            },
        };
        let named = |error| format!("the list of private texts, {}: {error}", file.display());
        let source = fs::read_to_string(&file).map_err(|error| named(error.to_string()))?;
        Ok(Some(Self::parse(&source).map_err(named)?))
    }

    /// One text a line. Empty lines and those that begin with `#` are none.
    fn parse(source: &str) -> Result<Self, String> {
        let mut by_start: HashMap<_, Vec<_>> = HashMap::new();
        for (number, line) in (1..).zip(source.lines()) {
            let text = line.trim().to_lowercase();
            if text.is_empty() || text.starts_with('#') {
                continue;
            }
            let Some(start) = text.as_bytes().first_chunk() else {
                return Err(format!(
                    "line {number} has fewer than {FEWEST_BYTES} characters"
                ));
            };
            by_start.entry(*start).or_default().push((number, text));
        }
        if by_start.is_empty() {
            return Err("it has no text".to_owned());
        }
        Ok(Self { by_start })
    }

    pub(super) fn len(&self) -> usize {
        self.by_start.values().map(Vec::len).sum()
    }

    /// Where `commit` has one of the texts: in the names of the people, the
    /// message, the name of a file or a line that it adds.
    ///
    /// # Errors
    ///
    /// Returns an error when Git cannot show the commit.
    pub(super) fn find(&self, root: &Path, commit: &Commit) -> PolicyResult<Vec<String>> {
        let mut findings = Vec::new();
        let mut add = |line: usize, place: &str| {
            findings.push(format!(
                "{}: the private text in line {line} of the list is in {place}",
                commit.id
            ));
        };
        for (place, text) in [
            ("its author or committer", &commit.people),
            ("its message", &commit.message),
        ] {
            for line in self.places(text).into_keys() {
                add(line, place);
            }
        }
        for change in &commit.changes {
            for line in self.places(&change.path.to_string_lossy()).into_keys() {
                add(line, "the name of a file");
            }
        }
        let options = ["--patch", "--unified=0", "--text", "--no-textconv"];
        let prefixes = ["--src-prefix=a/", "--dst-prefix=b/"];
        let patch = git::text(
            root,
            [&SHOW[..], &options, &prefixes, &[commit.id.as_str()]].concat(),
        )?;
        let files = added(&patch)
            .ok_or_else(|| format!("git shows the lines of {} in an unknown form", commit.id))?;
        for (file, lines) in files {
            for (line, place) in self.in_lines(file, &lines) {
                add(line, &place);
            }
        }
        Ok(findings)
    }

    /// The lines of the list whose text stands in `text`, each with the place
    /// where it stands first in the small letters of `text`.
    fn places(&self, text: &str) -> BTreeMap<usize, usize> {
        let text = text.to_lowercase();
        let mut places = BTreeMap::new();
        for (place, start) in text.as_bytes().array_windows().enumerate() {
            for (line, private) in self.by_start.get(start).into_iter().flatten() {
                if text
                    .as_bytes()
                    .get(place..)
                    .is_some_and(|rest| rest.starts_with(private.as_bytes()))
                {
                    let _first = places.entry(*line).or_insert(place);
                }
            }
        }
        places
    }

    /// The first place of each text in the lines that a commit adds to a file.
    fn in_lines(&self, file: &str, added: &[(usize, &str)]) -> BTreeMap<usize, String> {
        let lines: Vec<_> = added.iter().map(|(_, line)| *line).collect();
        // A key can stand in source as a list of bytes, over many lines.
        let digits: String = lines.iter().map(|line| bare_digits(line)).collect();
        let mut places: BTreeMap<_, _> = self
            .places(&digits)
            .into_keys()
            .filter(|line| self.is_key(*line))
            .map(|line| (line, format!("{file}, as a list of bytes")))
            .collect();
        let whole = lines.join("\n").to_lowercase();
        places.extend(self.places(&whole).into_iter().filter_map(|(line, place)| {
            let before = whole.get(..place)?.matches('\n').count();
            let (number, _) = added.get(before)?;
            Some((line, format!("{file}:{number}")))
        }));
        places
    }

    /// Whether the text in a line of the list is a key in hexadecimal digits.
    fn is_key(&self, line: usize) -> bool {
        self.by_start.values().flatten().any(|(number, text)| {
            *number == line
                && text.len() >= KEY_DIGITS
                && text.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    }
}

/// The file that Git's setting names, if there is one.
fn setting(root: &Path) -> PolicyResult<Option<PathBuf>> {
    // `--default` makes a missing setting an empty answer in place of an error.
    let arguments = ["config", "--type=path", "--default=", "--get", SETTING];
    let answer = git::text(root, arguments)?;
    let file = answer.trim_end_matches(['\r', '\n']);
    Ok((!file.is_empty()).then(|| root.join(file)))
}

/// The letters and digits of a line without `0x`, so that `0x12, 0xab` becomes
/// `12ab`.
fn bare_digits(line: &str) -> String {
    line.replace("0x", "")
        .replace("\\x", "")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

/// The lines that a patch without context adds, with their numbers, by file.
/// `None` if this is no such patch.
fn added(patch: &str) -> Option<BTreeMap<&str, Vec<(usize, &str)>>> {
    let mut files: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut file = "";
    let mut hunk = Hunk::default();
    for line in patch.split('\n') {
        if hunk.removed > 0 && line.starts_with('-') {
            hunk.removed -= 1;
        } else if hunk.added > 0
            && let Some(text) = line.strip_prefix('+')
        {
            files.entry(file).or_default().push((hunk.line, text));
            hunk.added -= 1;
            hunk.line += 1;
        } else if let Some(ranges) = line.strip_prefix("@@ ") {
            hunk = Hunk::parse(ranges)?;
        } else if let Some(name) = line.strip_prefix("+++ ") {
            // Git puts a name with a quote or a control character in quotes, and
            // a tab after one with a space.
            let name = name.trim_end_matches('\t').trim_matches('"');
            file = name.strip_prefix("b/").unwrap_or(name);
        }
    }
    (hunk.removed == 0 && hunk.added == 0).then_some(files)
}

/// What is left of a part of a patch.
#[derive(Debug, Default, PartialEq, Eq)]
struct Hunk {
    removed: usize,
    added: usize,
    /// The number of the next line that is added.
    line: usize,
}

impl Hunk {
    /// Read `-12,3 +14,2 @@ ...`. A range without a count has one line.
    fn parse(ranges: &str) -> Option<Self> {
        let mut ranges = ranges.split(' ');
        let mut range = |sign| {
            let (start, count) = {
                let range = ranges.next()?.strip_prefix::<char>(sign)?;
                range.split_once(',').unwrap_or((range, "1"))
            };
            Some((start.parse::<usize>().ok()?, count.parse::<usize>().ok()?))
        };
        let (_, removed) = range('-')?;
        let (line, added) = range('+')?;
        Some(Self {
            removed,
            added,
            line,
        })
    }
}
