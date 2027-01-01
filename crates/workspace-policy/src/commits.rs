//! Rules for the commits that a push would publish: a signature, a message in
//! the form of this workspace, one large commit for a package in place of many
//! small ones, no tiny one beside it, and nothing private in them.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::config::{CommitRules, Policy};
use crate::prose::EM_DASH;
use crate::{PolicyResult, git};

use private::PrivateTexts;

mod private;
#[cfg(test)]
mod tests;

/// The commits that a push of the current branch would publish.
const UNPUBLISHED: &str = "@{upstream}..HEAD";

/// What a check without a finding has looked at.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Checked {
    pub(crate) commits: usize,
    /// How many private texts it looked for, or `None` without a list of them.
    pub(crate) private_texts: Option<usize>,
}

/// A commit as the rules look at it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Commit {
    /// The short name.
    id: String,
    /// What Git says about the signature, in the letters of `%G?`.
    signature: String,
    /// The names and mail addresses of the author and the committer.
    people: String,
    message: String,
    changes: Vec<Change>,
}

/// A file that a commit changes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    path: PathBuf,
    /// The lines that go and those that come.
    lines: usize,
}

/// Check the commits in `range`, or those that the upstream branch does not
/// have.
///
/// `private` names a file with texts that must not be published, one a line. In
/// its place, Git's setting `policy.private` can name it.
///
/// # Errors
///
/// Names each commit that breaks a rule, and what is wrong with it. The policy
/// file has to have the table `commits`, and Git has to know the commits.
pub(crate) fn check(
    root: &Path,
    policy: &Policy,
    range: Option<&str>,
    private: Option<&Path>,
) -> PolicyResult<Checked> {
    let rules = policy
        .commits
        .as_ref()
        .ok_or("the policy file has no table `commits`")?;
    let private = PrivateTexts::read(root, private)?;
    let commits = read(root, range.unwrap_or(UNPUBLISHED))?;
    let mut findings = findings(policy, rules, &commits);
    if let Some(private) = &private {
        for commit in &commits {
            findings.extend(private.find(root, commit)?);
        }
    }
    if findings.is_empty() {
        return Ok(Checked {
            commits: commits.len(),
            private_texts: private.map(|texts| texts.len()),
        });
    }
    Err(format!(
        "{} findings in {} commits\n{}",
        findings.len(),
        commits.len(),
        findings.join("\n")
    )
    .into())
}

/// The commits of a range, the oldest first.
fn read(root: &Path, range: &str) -> PolicyResult<Vec<Commit>> {
    let arguments = [
        "rev-list",
        "--reverse",
        "--abbrev-commit",
        "--end-of-options",
        range,
        "--",
    ];
    git::text(root, arguments)?
        .lines()
        .map(|id| read_one(root, id))
        .collect()
}

fn read_one(root: &Path, id: &str) -> PolicyResult<Commit> {
    let format = "--format=%G?%n%an <%ae>, %cn <%ce>%n%B";
    let text = git::text(root, ["show", "--no-patch", format, id])?;
    let mut parts = text.splitn(3, '\n');
    let (Some(signature), Some(people), Some(message)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(format!("git shows commit {id} in an unknown form").into());
    };
    let numbers = git::text(root, [&SHOW[..], &["--numstat", "-z", id]].concat())?;
    Ok(Commit {
        id: id.to_owned(),
        signature: signature.to_owned(),
        people: people.to_owned(),
        message: message.trim_end().to_owned(),
        changes: numbers
            .split_terminator('\0')
            .map(|entry| {
                Change::parse(entry)
                    .ok_or_else(|| format!("git shows a change of {id} in an unknown form").into())
            })
            .collect::<PolicyResult<_>>()?,
    })
}

/// How Git shows what a commit changes. A merge is compared with its first
/// parent. A file that was moved counts as one that goes and one that comes.
const SHOW: [&str; 5] = [
    "show",
    "--format=",
    "--no-renames",
    "--diff-merges=first-parent",
    "--no-ext-diff",
];

impl Change {
    /// Read a line of `--numstat`: `12<tab>3<tab>path`, with `-` for the numbers
    /// of a file that is no text.
    fn parse(entry: &str) -> Option<Self> {
        let mut fields = entry.splitn(3, '\t');
        let mut number = || match fields.next()? {
            "-" => Some(0),
            digits => digits.parse::<usize>().ok(),
        };
        let lines = number()?.checked_add(number()?)?;
        Some(Self {
            path: fields.next()?.into(),
            lines,
        })
    }
}

impl Commit {
    fn subject(&self) -> &str {
        self.message.lines().next().unwrap_or_default()
    }

    /// The scope of the message and what stands after it.
    fn scope(&self) -> Option<(&str, &str)> {
        self.subject().split_once(": ")
    }

    fn lines(&self) -> usize {
        self.changes.iter().map(|change| change.lines).sum()
    }
}

/// What the commits of a push are together.
struct Push<'a> {
    policy: &'a Policy,
    rules: &'a CommitRules,
    /// How many commits each package has. `None` stands for all scopes that are
    /// no package, such as `docs` and `ci`.
    commits_of: BTreeMap<Option<&'a str>, usize>,
    /// Whether one of them is large enough to take a small change along.
    has_large: bool,
}

/// What is wrong with the commits, in their order.
fn findings(policy: &Policy, rules: &CommitRules, commits: &[Commit]) -> Vec<String> {
    let push = Push::new(policy, rules, commits);
    let mut findings = Vec::new();
    for commit in commits {
        let mut add = |finding: &str| findings.push(format!("{}: {finding}", commit.id));
        match commit.signature.as_str() {
            "G" | "U" => {}
            "N" => add("no signature"),
            "E" => add("a signature that Git cannot check here"),
            _ => add("a signature that is not valid"),
        }
        if commit.message.contains(EM_DASH) {
            add("an em dash (U+2014) in the message");
        }
        if commit.message.lines().any(names_a_co_author) {
            add("a line `Co-Authored-By` in the message");
        }
        if let Some(mark) = ["fixup! ", "squash! ", "amend! "]
            .into_iter()
            .find(|mark| commit.subject().starts_with(mark))
        {
            add(&format!(
                "`{}` is not folded into its commit",
                mark.trim_end()
            ));
            continue;
        }
        let Some((scope, description)) = commit
            .scope()
            .filter(|(scope, _)| is_scope(policy, rules, scope))
        else {
            add(&format!(
                "no scope at the start of the message, such as `{}: `: {}",
                policy
                    .packages
                    .first()
                    .map_or("docs", |package| package.name.as_str()),
                commit.subject()
            ));
            continue;
        };
        if starts_like_a_sentence(description) {
            add("a capital letter after the scope");
        }
        for finding in push.foreign_changes(scope, commit) {
            add(&finding);
        }
        if let Some(finding) = push.wrong_size(scope, commit.lines()) {
            add(&finding);
        }
    }
    findings
}

impl<'a> Push<'a> {
    fn new(policy: &'a Policy, rules: &'a CommitRules, commits: &'a [Commit]) -> Self {
        let mut commits_of: BTreeMap<_, usize> = BTreeMap::new();
        for (scope, _) in commits.iter().filter_map(Commit::scope) {
            *commits_of.entry(package_of(rules, scope)).or_default() += 1;
        }
        Self {
            policy,
            rules,
            commits_of,
            has_large: commits
                .iter()
                .any(|commit| commit.lines() >= rules.fewest_lines),
        }
    }

    /// What a commit of `scope` changes although it needs another commit. A
    /// small change of a package without a commit of its own can go along with
    /// a larger one.
    fn foreign_changes(&self, scope: &str, commit: &Commit) -> Vec<String> {
        if self.rules.scopes.contains(scope) {
            return Vec::new();
        }
        let mut findings = Vec::new();
        let mut lines_of: BTreeMap<&str, usize> = BTreeMap::new();
        for change in &commit.changes {
            let Some(owner) = owner(self.policy, self.rules, &change.path) else {
                continue;
            };
            if owner != scope && self.commits_of.contains_key(&Some(owner)) {
                findings.push(format!(
                    "a commit of {scope} changes a file of {owner}, which has a commit of its own: {}",
                    change.path.display()
                ));
            } else {
                *lines_of.entry(owner).or_default() += change.lines;
            }
        }
        let own = lines_of.remove(scope);
        for (owner, lines) in lines_of {
            if lines >= self.rules.fewest_lines {
                findings.push(format!(
                    "a commit of {scope} changes {lines} lines of {owner}: from {} lines on they need a commit of their own",
                    self.rules.fewest_lines
                ));
            } else if own.is_none_or(|own| lines > own) {
                findings.push(format!(
                    "a commit of {scope} changes more of {owner} than of {scope}"
                ));
            }
        }
        findings
    }

    /// What is wrong with the number of changed lines of a commit of `scope`.
    fn wrong_size(&self, scope: &str, lines: usize) -> Option<String> {
        let fewest = self.rules.fewest_lines;
        if lines >= fewest {
            return None;
        }
        let package = package_of(self.rules, scope);
        let others = self.commits_of.get(&package).map_or(0, |count| count - 1);
        if others > 0 {
            let (who, whom) = package.map_or_else(
                || {
                    let who = "the scopes without a package have";
                    (who.to_owned(), "all of them")
                },
                |package| (format!("{package} has"), "a package"),
            );
            return Some(format!(
                "{lines} changed lines, and {who} {others} more here: one commit for {whom}, or each with {fewest} lines or more"
            ));
        }
        let tiny = self.rules.tiny_lines;
        (self.has_large && lines < tiny).then(|| {
            format!("{lines} changed lines: fold fewer than {tiny} into the commit they belong to")
        })
    }
}

fn names_a_co_author(line: &str) -> bool {
    line.get(..15)
        .is_some_and(|start| start.eq_ignore_ascii_case("co-authored-by:"))
}

/// Whether a description begins like a sentence. `CAT` and `D-STAR` begin with
/// a capital letter, too, but are names.
fn starts_like_a_sentence(description: &str) -> bool {
    let mut characters = description.chars();
    characters.next().is_some_and(char::is_uppercase)
        && characters.next().is_some_and(char::is_lowercase)
}

fn is_scope(policy: &Policy, rules: &CommitRules, scope: &str) -> bool {
    rules.scopes.contains(scope)
        || rules.folders.contains_key(scope)
        || policy.packages.iter().any(|package| package.name == scope)
}

/// The package or the app of a scope, or `None` for one such as `docs`.
fn package_of<'a>(rules: &CommitRules, scope: &'a str) -> Option<&'a str> {
    (!rules.scopes.contains(scope)).then_some(scope)
}

/// The package or the app that has this file. A shared file belongs to none.
fn owner<'a>(policy: &'a Policy, rules: &'a CommitRules, path: &Path) -> Option<&'a str> {
    if rules.shared.contains(path) {
        return None;
    }
    let packages = policy
        .packages
        .iter()
        .map(|package| (package.name.as_str(), package.path.as_path()));
    let folders = rules
        .folders
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_path()));
    packages
        .chain(folders)
        .find(|(_, folder)| path.starts_with(folder))
        .map(|(name, _)| name)
}

/// A local branch with work that the current one does not have.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OtherBranch {
    pub(crate) name: String,
    /// The commits whose change the current branch does not have.
    pub(crate) commits: usize,
    /// How long ago the last one was made, in Git's words.
    pub(crate) age: String,
}

/// The local branches with work that the current one does not have, the newest
/// first.
///
/// A branch whose files were the same as in some commit of the current one has
/// none, also if its commits have been folded together since.
///
/// # Errors
///
/// Returns an error when Git cannot tell.
pub(crate) fn other_branches(root: &Path) -> PolicyResult<Vec<OtherBranch>> {
    let states = git::text(root, ["log", "--format=%T", "HEAD"])?;
    let states: HashSet<&str> = states.lines().collect();
    let list = git::text(
        root,
        [
            "for-each-ref",
            "--no-merged=HEAD",
            "--sort=-committerdate",
            "--format=%(tree) %(refname:short) %(committerdate:relative)",
            "refs/heads",
        ],
    )?;
    let mut branches = Vec::new();
    for line in list.lines() {
        let mut fields = line.splitn(3, ' ');
        let (Some(state), Some(name), Some(age)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(format!("git lists a branch in an unknown form: {line}").into());
        };
        if states.contains(state) {
            continue;
        }
        let range = format!("HEAD...refs/heads/{name}");
        let count = git::text(
            root,
            [
                "rev-list",
                "--count",
                "--right-only",
                "--cherry-pick",
                "--no-merges",
                &range,
            ],
        )?;
        let commits = count.trim().parse()?;
        if commits > 0 {
            branches.push(OtherBranch {
                name: name.to_owned(),
                commits,
                age: age.to_owned(),
            });
        }
    }
    Ok(branches)
}
