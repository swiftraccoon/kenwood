//! Strict parsing of the declarative workspace inventory.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use toml::{Table, Value};

use crate::PolicyResult;

/// A Cargo lint namespace supported by the workspace policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LintGroup {
    Rust,
    Clippy,
    Rustdoc,
}

impl LintGroup {
    /// Reject an unknown namespace before constructing a lint key.
    pub(crate) fn parse(value: &str) -> PolicyResult<Self> {
        match value {
            "rust" => Ok(Self::Rust),
            "clippy" => Ok(Self::Clippy),
            "rustdoc" => Ok(Self::Rustdoc),
            _ => Err(format!("unknown lint group {value}").into()),
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Clippy => "clippy",
            Self::Rustdoc => "rustdoc",
        }
    }
}

impl fmt::Display for LintGroup {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Cargo's arguments for the features of one run, such as
/// `--no-default-features --features dstar`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FeatureSet(Vec<String>);

impl FeatureSet {
    fn parse(value: &Value) -> PolicyResult<Self> {
        let text = value.as_str().ok_or("a feature set must be a string")?;
        let arguments: Vec<_> = text.split(' ').collect();
        let known = matches!(
            arguments.as_slice(),
            ["--all-features" | "--no-default-features"]
                | ["--features", _]
                | ["--no-default-features", "--features", _]
        );
        let set = Self(arguments.into_iter().map(str::to_owned).collect());
        if !known
            || set
                .names()
                .any(|name| name.is_empty() || name.starts_with('-'))
        {
            return Err(format!("unknown feature set {text:?}").into());
        }
        Ok(set)
    }

    pub(crate) fn arguments(&self) -> &[String] {
        &self.0
    }

    /// The features it names itself.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .skip_while(|argument| *argument != "--features")
            .skip(1)
            .flat_map(|names| names.split(','))
    }
}

impl fmt::Display for FeatureSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.join(" "))
    }
}

#[derive(Debug)]
pub(crate) struct Package {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    /// The feature sets to check besides the default one.
    pub(crate) features: Vec<FeatureSet>,
    /// The packages of the workspace that it depends on.
    pub(crate) uses: Vec<String>,
    /// The packages that only its tests and examples depend on.
    pub(crate) tests_use: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct Deviation {
    pub(crate) package: String,
    pub(crate) group: LintGroup,
    pub(crate) lint: String,
    pub(crate) level: String,
}

/// What a commit of this workspace looks like.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CommitRules {
    /// The fewest changed lines of a commit that is not the only one for its
    /// package.
    pub(crate) fewest_lines: usize,
    /// The fewest changed lines of a commit beside one that has `fewest_lines`
    /// and could take a smaller change along.
    pub(crate) tiny_lines: usize,
    /// The scopes besides the packages whose commits may change every file.
    /// Together they count as one package.
    pub(crate) scopes: BTreeSet<String>,
    /// The scopes besides the packages that have a folder of their own.
    pub(crate) folders: BTreeMap<String, PathBuf>,
    /// The files of a package that the commits of other scopes may change.
    pub(crate) shared: BTreeSet<PathBuf>,
}

#[derive(Debug)]
pub(crate) struct Policy {
    pub(crate) packages: Vec<Package>,
    pub(crate) fuzz: BTreeSet<PathBuf>,
    /// Files and directories whose text a program made.
    pub(crate) generated: Vec<PathBuf>,
    pub(crate) deviations: Vec<Deviation>,
    pub(crate) commits: Option<CommitRules>,
}

/// Text and contents of a TOML file. Each error names the file.
pub(crate) fn read(path: &Path) -> PolicyResult<(String, Table)> {
    let source =
        fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let table = source
        .parse::<Table>()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((source, table))
}

impl Policy {
    /// The packages with these names, or all of them if there is no name.
    pub(crate) fn select(&self, names: &[String]) -> PolicyResult<Vec<&Package>> {
        if names.is_empty() {
            return Ok(self.packages.iter().collect());
        }
        names
            .iter()
            .map(|name| {
                self.packages
                    .iter()
                    .find(|package| package.name == *name)
                    .ok_or_else(|| format!("no package {name} in the workspace").into())
            })
            .collect()
    }

    pub(crate) fn read(root: &Path) -> PolicyResult<Self> {
        let (_source, document) = read(&root.join(".config/rust-policy.toml"))?;
        keys(
            &document,
            &[
                "version",
                "generated",
                "commits",
                "packages",
                "fuzz",
                "deviations",
            ],
        )?;
        if document.get("version").and_then(Value::as_integer) != Some(1) {
            return Err("rust policy needs version = 1".into());
        }
        let packages = records(&document, "packages")?
            .iter()
            .map(parse_package)
            .collect::<PolicyResult<Vec<_>>>()?;
        if packages.is_empty() {
            return Err("rust policy needs at least one package".into());
        }
        let mut fuzz = BTreeSet::new();
        for record in records(&document, "fuzz")? {
            let record = record.as_table().ok_or("fuzz record must be a table")?;
            keys(record, &["manifest"])?;
            let manifest = relative_path(string(record, "manifest")?)?;
            if !fuzz.insert(manifest) {
                return Err("duplicate fuzz manifest in rust policy".into());
            }
        }
        let generated = records(&document, "generated")?
            .iter()
            .map(|path| relative_path(path.as_str().ok_or("generated path must be a string")?))
            .collect::<PolicyResult<Vec<_>>>()?;
        let deviations = records(&document, "deviations")?
            .iter()
            .map(parse_deviation)
            .collect::<PolicyResult<Vec<_>>>()?;
        let commits = document.get("commits").map(parse_commits).transpose()?;
        Ok(Self {
            packages,
            fuzz,
            generated,
            deviations,
            commits,
        })
    }
}

fn parse_commits(value: &Value) -> PolicyResult<CommitRules> {
    let record = value.as_table().ok_or("commits must be a table")?;
    keys(
        record,
        &["fewest_lines", "tiny_lines", "scopes", "folders", "shared"],
    )?;
    let lines = |name: &str| {
        record
            .get(name)
            .and_then(Value::as_integer)
            .and_then(|lines| usize::try_from(lines).ok())
            .ok_or_else(|| format!("{name} must be a number of lines"))
    };
    let fewest_lines = lines("fewest_lines")?;
    let tiny_lines = lines("tiny_lines")?;
    if tiny_lines > fewest_lines {
        return Err("tiny_lines is more than fewest_lines".into());
    }
    let mut scopes = BTreeSet::new();
    for scope in records(record, "scopes")? {
        let scope = scope.as_str().ok_or("a scope must be a string")?;
        if !scopes.insert(scope.to_owned()) {
            return Err(format!("duplicate scope {scope}").into());
        }
    }
    let folders = match record.get("folders") {
        None => BTreeMap::new(),
        Some(folders) => folders
            .as_table()
            .ok_or("folders must be a table")?
            .iter()
            .map(|(name, path)| {
                let path = path.as_str().ok_or("the folder of a scope is a string")?;
                Ok((name.clone(), relative_path(path)?))
            })
            .collect::<PolicyResult<_>>()?,
    };
    let mut shared = BTreeSet::new();
    for path in records(record, "shared")? {
        let path = relative_path(path.as_str().ok_or("a shared path must be a string")?)?;
        if !shared.insert(path) {
            return Err("duplicate shared path".into());
        }
    }
    Ok(CommitRules {
        fewest_lines,
        tiny_lines,
        scopes,
        folders,
        shared,
    })
}

fn parse_package(value: &Value) -> PolicyResult<Package> {
    let record = value.as_table().ok_or("package record must be a table")?;
    keys(record, &["name", "path", "features", "uses", "tests_use"])?;
    let mut features = Vec::new();
    for value in records(record, "features")? {
        let set = FeatureSet::parse(value)?;
        if features.contains(&set) {
            return Err(format!("duplicate feature set {set}").into());
        }
        features.push(set);
    }
    Ok(Package {
        name: string(record, "name")?.to_owned(),
        path: relative_path(string(record, "path")?)?,
        features,
        uses: package_names(record, "uses")?,
        tests_use: package_names(record, "tests_use")?,
    })
}

/// The names in an array of a package, which are sorted.
fn package_names(record: &Table, field: &str) -> PolicyResult<Vec<String>> {
    let names = records(record, field)?
        .iter()
        .map(|name| name.as_str().ok_or("a used package must be a string"))
        .collect::<Result<Vec<_>, _>>()?;
    if !names.is_sorted_by(|first, second| first < second) {
        return Err(format!("{field} must be sorted and name a package once").into());
    }
    Ok(names.into_iter().map(str::to_owned).collect())
}

fn parse_deviation(value: &Value) -> PolicyResult<Deviation> {
    let record = value.as_table().ok_or("deviation record must be a table")?;
    keys(record, &["package", "group", "lint", "level", "reason"])?;
    let _reason = string(record, "reason")?;
    let group = LintGroup::parse(string(record, "group")?)?;
    let level = string(record, "level")?;
    if level != "omitted" {
        let (name, priority) = level
            .split_once(':')
            .map_or((level, None), |(name, priority)| (name, Some(priority)));
        if !["allow", "warn", "force-warn", "deny", "forbid"].contains(&name) {
            return Err(format!("unknown lint level {level}").into());
        }
        if let Some(priority) = priority {
            let _priority = priority.parse::<i64>()?;
        }
    }
    Ok(Deviation {
        package: string(record, "package")?.to_owned(),
        group,
        lint: string(record, "lint")?.to_owned(),
        level: level.to_owned(),
    })
}

pub(crate) fn relative_path(value: &str) -> PolicyResult<PathBuf> {
    let path = PathBuf::from(value);
    if value.is_empty()
        || !value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '/' | '_' | '-' | '.')
        })
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(format!("policy path must be a portable relative path: {value:?}").into());
    }
    Ok(path)
}

pub(crate) fn string<'a>(record: &'a Table, key: &str) -> PolicyResult<&'a str> {
    let value = record
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string {key}"))?;
    if value.trim().is_empty() {
        return Err(format!("empty string {key}").into());
    }
    Ok(value)
}

pub(crate) fn keys(record: &Table, allowed: &[&str]) -> PolicyResult<()> {
    for key in record.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown policy field {key}").into());
        }
    }
    Ok(())
}

fn records<'a>(record: &'a Table, key: &str) -> PolicyResult<&'a [Value]> {
    match record.get(key) {
        None => Ok(&[]),
        Some(Value::Array(values)) => Ok(values),
        Some(_) => Err(format!("{key} must be an array").into()),
    }
}
