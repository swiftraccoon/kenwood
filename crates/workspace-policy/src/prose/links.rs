//! Links of Markdown to files of the workspace and to headings.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use super::{has_extension, markdown};

/// The address of the repository.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The files that a link can lead to.
#[derive(Debug)]
pub(super) struct Files<'a> {
    root: &'a Path,
    /// Every file, and every folder that has one.
    paths: BTreeSet<PathBuf>,
}

impl<'a> Files<'a> {
    pub(super) fn new(root: &'a Path, files: &[PathBuf]) -> Self {
        let paths = files
            .iter()
            .flat_map(|file| file.ancestors())
            .map(Path::to_path_buf)
            .collect();
        Self { root, paths }
    }

    /// The numbers of the lines in the document `from` with a link that leads
    /// nowhere, counted from 1.
    pub(super) fn broken_links(&self, from: &Path, source: &str) -> Vec<usize> {
        let lines: Vec<&str> = source.lines().collect();
        markdown::outside_code(&lines)
            .filter(|(_, line)| {
                targets(&markdown::without_code(line))
                    .filter_map(|target| destination(from, target))
                    .any(|(file, heading)| !self.has(&file, heading))
            })
            .map(|(number, _)| number)
            .collect()
    }

    fn has(&self, file: &Path, heading: Option<&str>) -> bool {
        self.paths.contains(file)
            && heading.is_none_or(|heading| {
                !has_extension(file, "md")
                    || fs::read_to_string(self.root.join(file))
                        .is_ok_and(|source| headings(&source).contains(heading))
            })
    }
}

/// The addresses in the links of `text`, as they are written.
fn targets(text: &str) -> impl Iterator<Item = &str> {
    let definition = text
        .trim_start()
        .strip_prefix('[')
        .and_then(|name| name.split_once("]:"))
        .map(|(_, target)| target.trim_start());
    ["](", "href=\"", "src=\""]
        .into_iter()
        .flat_map(|mark| text.split(mark).skip(1))
        .chain(definition)
        .map(|target| target.trim_start_matches('<'))
        .filter_map(|target| target.split([')', '>', '"', ' ']).next())
}

/// The file and the heading that `target` names in a document, or `None` for an
/// address elsewhere and for an item of Rust, which rustdoc checks.
fn destination<'a>(from: &Path, target: &'a str) -> Option<(PathBuf, Option<&'a str>)> {
    let (place, heading) = match target.split_once('#') {
        Some((place, heading)) => (place, Some(heading)),
        None => (target, None),
    };
    let file = if let Some(address) = place.strip_prefix(REPOSITORY) {
        let file = ["/tree/main", "/blob/main"]
            .into_iter()
            .find_map(|branch| address.strip_prefix(branch))?;
        PathBuf::from(file.trim_start_matches('/'))
    } else if place.is_empty() {
        from.to_path_buf()
    } else if place.contains(':') || !place.contains(['.', '/']) {
        return None;
    } else {
        from.with_file_name(place)
    };
    Some((without_dots(&file), heading))
}

/// `path` with `.` and `..` carried out. What leads out of the workspace keeps
/// its `..`, and no file has such a path.
fn without_dots(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if result.file_name().is_some() => {
                let _went_up = result.pop();
            }
            _ => result.push(component),
        }
    }
    result
}

/// The headings of a document, in the form that a link names them.
fn headings(source: &str) -> BTreeSet<String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut names = BTreeSet::new();
    for (_, line) in markdown::outside_code(&lines) {
        let Some((marks, heading)) = line.split_once(' ') else {
            continue;
        };
        if !(1..=6).contains(&marks.len()) || marks.contains(|mark: char| mark != '#') {
            continue;
        }
        let name: String = heading
            .trim()
            .to_lowercase()
            .chars()
            .filter(|kept| kept.is_alphanumeric() || matches!(kept, ' ' | '-' | '_'))
            .map(|kept| if kept == ' ' { '-' } else { kept })
            .collect();
        let another = (1..).map(|count| format!("{name}-{count}"));
        let free = std::iter::once(name.clone())
            .chain(another)
            .find(|name| !names.contains(name));
        names.extend(free);
    }
    names
}
