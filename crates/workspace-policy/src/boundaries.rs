//! Which packages use each other, and that none hands out the items of another.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::PolicyResult;
use crate::config::{self, Policy};

/// Compare the packages that each package uses with the policy file, and look
/// for items of another package in its public names.
pub(crate) fn check(root: &Path, policy: &Policy) -> PolicyResult<()> {
    let mut manifests = Vec::new();
    // The name of each library in Rust source, and its package.
    let mut libraries = BTreeMap::new();
    for package in &policy.packages {
        let directory = root.join(&package.path);
        let (_source, manifest) = config::read(&directory.join("Cargo.toml"))?;
        let library = manifest
            .get("lib")
            .and_then(|library| library.get("name"))
            .and_then(Value::as_str)
            .map_or_else(|| package.name.replace('-', "_"), str::to_owned);
        let _previous = libraries.insert(library, package.name.as_str());
        manifests.push((package, directory, manifest));
    }
    let names: BTreeSet<&str> = policy
        .packages
        .iter()
        .map(|package| package.name.as_str())
        .collect();

    let mut findings = Vec::new();
    for (package, directory, manifest) in &manifests {
        let uses = used(manifest, &["dependencies", "build-dependencies"], &names);
        let mut tests_use = used(manifest, &["dev-dependencies"], &names);
        tests_use.retain(|name| !uses.contains(name));
        for (field, listed, found) in [
            ("uses", &package.uses, &uses),
            ("tests_use", &package.tests_use, &tests_use),
        ] {
            let listed: BTreeSet<&str> = listed.iter().map(String::as_str).collect();
            for name in found.difference(&listed) {
                findings.push(format!(
                    "{} depends on {name}, which its `{field}` in the policy file does not list",
                    package.name
                ));
            }
            for name in listed.difference(found) {
                findings.push(format!(
                    "{} does not depend on {name}, which its `{field}` in the policy file lists",
                    package.name
                ));
            }
        }
        for path in rust_sources(&directory.join("src"))? {
            let source = fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            for (line, library) in handed_out(&source, |name| libraries.contains_key(name)) {
                findings.push(format!(
                    "{}:{line}: `pub use` of {library}; its users import it from there",
                    path.strip_prefix(root).unwrap_or(&path).display()
                ));
            }
        }
    }
    if findings.is_empty() {
        return Ok(());
    }
    Err(findings.join("\n").into())
}

/// The packages of the workspace in the `sections` of a manifest, those for one
/// platform included.
fn used<'a>(manifest: &Table, sections: &[&str], names: &BTreeSet<&'a str>) -> BTreeSet<&'a str> {
    let platforms = manifest
        .get("target")
        .and_then(Value::as_table)
        .into_iter()
        .flat_map(Table::values)
        .filter_map(Value::as_table);
    std::iter::once(manifest)
        .chain(platforms)
        .flat_map(|table| sections.iter().filter_map(|section| table.get(*section)))
        .filter_map(Value::as_table)
        .flatten()
        .filter_map(|(key, dependency)| {
            let name = dependency
                .get("package")
                .and_then(Value::as_str)
                .unwrap_or(key);
            names.get(name).copied()
        })
        .collect()
}

/// Every Rust file below `directory`, in the order of the paths.
fn rust_sources(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut sources = Vec::new();
    let mut directories = vec![directory.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.is_dir() {
                directories.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                sources.push(path);
            }
        }
    }
    sources.sort();
    Ok(sources)
}

/// Each `pub use` of a library, with the number of its line.
fn handed_out(source: &str, is_library: impl Fn(&str) -> bool) -> Vec<(usize, &str)> {
    let is_module = |name: &str| {
        source.lines().any(|line| {
            let line = line.trim_start();
            let line = line.strip_prefix("pub ").unwrap_or(line);
            line.strip_prefix("mod ")
                .and_then(|line| line.strip_prefix(name))
                .is_some_and(|rest| rest.starts_with([';', ' ']))
        })
    };
    let mut found = Vec::new();
    let mut start = 0;
    for (index, line) in source.split_inclusive('\n').enumerate() {
        let text = line.trim_start();
        let at = start + (line.len() - text.len());
        start += line.len();
        let Some(rest) = text.strip_prefix("pub use ") else {
            continue;
        };
        let item = source.get(at + (text.len() - rest.len())..).unwrap_or(rest);
        let item = item.split_once(';').map_or(item, |(item, _)| item);
        for root in roots(item) {
            // `::name` is always a library; a module of this file hides one.
            let (name, is_hidden) = root
                .strip_prefix("::")
                .map_or_else(|| (root, is_module(root)), |name| (name, false));
            if is_library(name) && !is_hidden {
                found.push((index + 1, name));
            }
        }
    }
    found
}

/// The first name of each path of a `use` item, with the `::` before it.
fn roots(item: &str) -> Vec<&str> {
    let item = item.trim();
    let Some(group) = item.strip_prefix('{') else {
        return vec![root(item)];
    };
    let mut depth = 0_usize;
    group
        .split(|character: char| {
            match character {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            character == ',' && depth == 0
        })
        .map(root)
        .collect()
}

/// The first name of a path, with the `::` before it.
fn root(path: &str) -> &str {
    let path = path.trim();
    let name = path.strip_prefix("::").unwrap_or(path);
    let rest =
        name.trim_start_matches(|character: char| character.is_alphanumeric() || character == '_');
    path.strip_suffix(rest).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::{handed_out, roots};

    #[test]
    fn a_use_item_starts_at_each_of_its_roots() {
        for (item, expected) in [
            ("alpha::Item", &["alpha"][..]),
            ("::alpha::{Item, Other}", &["::alpha"]),
            ("alpha as other", &["alpha"]),
            (
                "{alpha::{Item, Other}, ::beta_2::Item,\n    crate::own}",
                &["alpha", "::beta_2", "crate"],
            ),
        ] {
            assert_eq!(roots(item), expected, "{item}");
        }
    }

    #[test]
    fn only_a_public_use_of_a_library_is_found() {
        let source = "\
//! pub use alpha::Documented;
use alpha::Private;
pub(crate) use alpha::Internal;
pub use alphabet::Other;
pub use alpha::Item;
pub mod inner {
    pub use {
        beta::Item,
        crate::own::Item as Own,
    };
}
pub use alpha as core;
";
        let is_library = |name: &str| ["alpha", "beta"].contains(&name);
        assert_eq!(
            handed_out(source, is_library),
            [(5, "alpha"), (7, "beta"), (12, "alpha")]
        );
    }

    #[test]
    fn a_module_with_the_name_of_a_library_is_no_library() {
        let source = "\
pub mod alpha;
pub use alpha::Own;
pub use ::alpha::Item;
";
        let is_library = |name: &str| name == "alpha";
        assert_eq!(handed_out(source, is_library), [(3, "alpha")]);
        assert_eq!(
            handed_out("mod alphabet;\npub use alpha::Item;\n", is_library),
            [(2, "alpha")]
        );
    }
}
