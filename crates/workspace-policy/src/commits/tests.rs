//! What is wrong with a commit, and what is not.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{Change, Checked, Commit, OtherBranch, check, findings, other_branches};
use crate::PolicyResult;
use crate::config::{CommitRules, Package, Policy};
use crate::prose::EM_DASH;

/// Two packages, an app and the scopes `ci` and `docs`. A commit that is not
/// the only one has at least ten lines, and fewer than three are tiny.
fn policy() -> Policy {
    let package = |name: &str, path: &str| Package {
        name: name.to_owned(),
        path: path.into(),
        features: Vec::new(),
        uses: Vec::new(),
        tests_use: Vec::new(),
    };
    Policy {
        packages: vec![package("alpha", "crates/a"), package("beta", "crates/beta")],
        fuzz: BTreeSet::new(),
        generated: Vec::new(),
        deviations: Vec::new(),
        commits: Some(CommitRules {
            fewest_lines: 10,
            tiny_lines: 3,
            scopes: BTreeSet::from(["ci".to_owned(), "docs".to_owned()]),
            folders: BTreeMap::from([("app".to_owned(), PathBuf::from("apps/app"))]),
            shared: BTreeSet::from([PathBuf::from("crates/a/CHANGELOG.md")]),
        }),
    }
}

/// A signed commit with one changed file.
fn commit(message: &str, path: &str, lines: usize) -> Commit {
    Commit {
        id: "c1".to_owned(),
        signature: "G".to_owned(),
        people: String::new(),
        message: message.to_owned(),
        changes: vec![Change {
            path: path.into(),
            lines,
        }],
    }
}

fn found(commits: &[Commit]) -> PolicyResult<Vec<String>> {
    let policy = policy();
    let rules = policy.commits.as_ref().ok_or("the policy has rules")?;
    Ok(findings(&policy, rules, commits))
}

#[test]
fn a_commit_that_follows_the_rules_has_no_finding() -> PolicyResult<()> {
    for commit in [
        commit(
            "alpha: read a file\n\nIt was not read.",
            "crates/a/src/lib.rs",
            1,
        ),
        commit("alpha: D-STAR and CAT begin like this", "crates/a/x", 1),
        commit("app: open a window", "apps/app/main.swift", 1),
        commit("beta: tell what is new", "crates/a/CHANGELOG.md", 1),
        commit("beta: join the workspace", "Cargo.toml", 1),
        commit("docs: correct the links", "crates/a/README.md", 1),
    ] {
        let found = found(std::slice::from_ref(&commit))?;
        assert_eq!(found, [""; 0], "{}", commit.message);
    }
    Ok(())
}

#[test]
fn a_message_has_a_scope_and_the_form_of_this_workspace() -> PolicyResult<()> {
    let dash = format!("alpha: one {EM_DASH} two");
    for (message, finding) in [
        ("read a file", "no scope at the start of the message"),
        (
            "gamma: read a file",
            "such as `alpha: `: gamma: read a file",
        ),
        ("alpha:read a file", "no scope at the start of the message"),
        ("workspace: read a file", "no scope at the start"),
        ("alpha: Read a file", "a capital letter after the scope"),
        (&dash, "an em dash (U+2014) in the message"),
        (
            "alpha: read\n\nCo-authored-by: Somebody <a@example.org>",
            "a line `Co-Authored-By` in the message",
        ),
        (
            "fixup! alpha: read",
            "`fixup!` is not folded into its commit",
        ),
        (
            "amend! alpha: read",
            "`amend!` is not folded into its commit",
        ),
    ] {
        let found = found(&[commit(message, "crates/a/src/lib.rs", 1)])?;
        assert!(
            matches!(found.as_slice(), [one] if one.starts_with("c1: ") && one.contains(finding)),
            "{message:?}: {found:?}"
        );
    }
    Ok(())
}

#[test]
fn a_commit_has_a_good_signature() -> PolicyResult<()> {
    for (signature, finding) in [
        ("G", None),
        ("U", None),
        ("N", Some("c1: no signature")),
        ("E", Some("c1: a signature that Git cannot check here")),
        ("B", Some("c1: a signature that is not valid")),
        ("R", Some("c1: a signature that is not valid")),
    ] {
        let mut commit = commit("alpha: read a file", "crates/a/src/lib.rs", 1);
        signature.clone_into(&mut commit.signature);
        assert_eq!(found(&[commit])?, finding.as_slice(), "{signature}");
    }
    Ok(())
}

#[test]
fn the_scope_is_the_package_with_the_most_changes() -> PolicyResult<()> {
    for (scope, path, owner) in [
        ("alpha", "crates/beta/src/lib.rs", "beta"),
        ("alpha", "apps/app/main.swift", "app"),
        ("app", "crates/a/src/lib.rs", "alpha"),
    ] {
        // A picture has no lines.
        for lines in [0, 1] {
            assert_eq!(
                found(&[commit(&format!("{scope}: read"), path, lines)])?,
                [format!(
                    "c1: a commit of {scope} changes more of {owner} than of {scope}"
                )]
            );
        }
    }
    Ok(())
}

#[test]
fn a_small_change_goes_along_with_the_commit_of_another_package() -> PolicyResult<()> {
    let with_beta = |own, foreign| {
        let mut commit = commit("alpha: read a file", "crates/a/x", own);
        commit.changes.push(Change {
            path: "crates/beta/x".into(),
            lines: foreign,
        });
        commit
    };
    assert_eq!(found(&[with_beta(9, 9)])?, [""; 0]);
    assert_eq!(
        found(&[with_beta(8, 9)])?,
        ["c1: a commit of alpha changes more of beta than of alpha"]
    );
    assert_eq!(
        found(&[with_beta(20, 10)])?,
        [
            "c1: a commit of alpha changes 10 lines of beta: from 10 lines on they need a commit \
             of their own"
        ]
    );
    assert_eq!(
        found(&[
            with_beta(20, 1),
            commit("beta: write a file", "crates/beta/y", 3)
        ])?,
        [
            "c1: a commit of alpha changes a file of beta, which has a commit of its own: \
             crates/beta/x"
        ]
    );
    Ok(())
}

#[test]
fn a_package_has_one_commit_or_large_ones() -> PolicyResult<()> {
    let small = commit("alpha: read a file", "crates/a/x", 9);
    let large = commit("alpha: write a file", "crates/a/x", 10);
    let other = commit("beta: read a file", "crates/beta/x", 3);
    assert_eq!(found(&[small.clone(), other.clone()])?, [""; 0]);
    assert_eq!(found(&[large.clone(), large.clone(), other])?, [""; 0]);
    let finding = "c1: 9 changed lines, and alpha has 1 more here: \
                   one commit for a package, or each with 10 lines or more";
    assert_eq!(found(&[small.clone(), large])?, [finding]);
    assert_eq!(found(&[small.clone(), small])?, [finding; 2]);
    Ok(())
}

#[test]
fn the_scopes_without_a_package_have_one_commit_together() -> PolicyResult<()> {
    let docs = commit("docs: name the tools", "README.md", 9);
    let ci = commit("ci: run the tests", "ci.sh", 9);
    assert_eq!(found(std::slice::from_ref(&docs))?, [""; 0]);
    let finding = "c1: 9 changed lines, and the scopes without a package have 1 more here: \
                   one commit for all of them, or each with 10 lines or more";
    assert_eq!(found(&[docs, ci])?, [finding; 2]);
    Ok(())
}

#[test]
fn a_tiny_commit_is_folded_into_a_large_one() -> PolicyResult<()> {
    let with_alpha = |lines, tiny: usize| {
        found(&[
            commit("alpha: read a file", "crates/a/x", lines),
            commit("beta: read a file", "crates/beta/x", tiny),
        ])
    };
    assert_eq!(with_alpha(10, 3)?, [""; 0]);
    // Without a large one, there is none to take it along.
    assert_eq!(with_alpha(9, 2)?, [""; 0]);
    assert_eq!(
        with_alpha(10, 2)?,
        ["c1: 2 changed lines: fold fewer than 3 into the commit they belong to"]
    );
    Ok(())
}

static NEXT_REPOSITORY: AtomicUsize = AtomicUsize::new(0);

/// A repository with one empty commit on `main`, without a signature.
struct Repository {
    root: PathBuf,
}

impl Repository {
    fn new() -> PolicyResult<Self> {
        let repository = Self {
            root: std::env::temp_dir().join(format!(
                "kenwood-commits-{}-{}",
                std::process::id(),
                NEXT_REPOSITORY.fetch_add(1, Ordering::Relaxed)
            )),
        };
        fs::create_dir(&repository.root)?;
        repository.git(&["init", "--quiet", "--initial-branch=main"])?;
        for (name, value) in [
            ("user.name", "Somebody"),
            ("user.email", "somebody@example.org"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            repository.git(&["config", name, value])?;
        }
        repository.git(&["commit", "--quiet", "--allow-empty", "-m", "docs: begin"])?;
        repository.git(&["tag", "begin"])?;
        Ok(repository)
    }

    fn git(&self, arguments: &[&str]) -> PolicyResult<()> {
        let status = Command::new("git")
            .args(arguments)
            .current_dir(&self.root)
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("git {} failed with {status}", arguments.join(" ")).into())
        }
    }

    fn commit(&self, message: &str, path: &str, contents: impl AsRef<[u8]>) -> PolicyResult<()> {
        let file = self.root.join(path);
        fs::create_dir_all(file.parent().ok_or("the file needs a folder")?)?;
        fs::write(file, contents)?;
        self.git(&["add", "--", path])?;
        self.git(&["commit", "--quiet", "-m", message])
    }

    /// Check what came after the first commit. Without a signature, each commit
    /// has a finding. The others come back without the name of the commit.
    fn others(&self, private: Option<&str>) -> PolicyResult<Vec<String>> {
        let list = self.root.join(".git/private.txt");
        if let Some(texts) = private {
            fs::write(&list, texts)?;
        }
        let list = private.map(|_| list.as_path());
        let error = check(&self.root, &policy(), Some("begin..HEAD"), list)
            .err()
            .ok_or("a commit without a signature has to be found")?
            .to_string();
        let (_, findings) = error
            .split_once('\n')
            .ok_or("the findings follow their number")?;
        Ok(findings
            .lines()
            .filter_map(|line| line.split_once(": "))
            .map(|(_, finding)| finding.to_owned())
            .filter(|finding| finding != "no signature")
            .collect())
    }
}

impl Drop for Repository {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn the_commits_of_a_range_are_read() -> PolicyResult<()> {
    let repository = Repository::new()?;
    assert_eq!(
        check(&repository.root, &policy(), Some("begin..HEAD"), None)?,
        Checked {
            commits: 0,
            private_texts: None
        }
    );
    let ten = "line\n".repeat(10);
    repository.commit("alpha: read a file", "crates/a/one", &ten)?;
    repository.commit("alpha: count nine lines", "crates/a/two", &ten[5..])?;
    repository.commit("beta: write a file", "crates/a/three \u{fc}", "1\n")?;
    repository.git(&["rm", "--quiet", "--", "crates/a/one"])?;
    repository.git(&["commit", "--quiet", "-m", "alpha: Drop a file"])?;
    assert_eq!(
        repository.others(None)?,
        [
            "9 changed lines, and alpha has 2 more here: one commit for a package, \
             or each with 10 lines or more",
            "a commit of beta changes a file of alpha, which has a commit of its own: \
             crates/a/three \u{fc}",
            "1 changed lines: fold fewer than 3 into the commit they belong to",
            "a capital letter after the scope",
        ]
    );
    Ok(())
}

#[test]
fn a_range_that_git_does_not_know_is_an_error() -> PolicyResult<()> {
    let repository = Repository::new()?;
    let range_of = |range| {
        check(&repository.root, &policy(), range, None)
            .err()
            .map(|error| error.to_string())
            .ok_or("Git must refuse the range")
    };
    let error = range_of(Some("nowhere..HEAD"))?;
    assert!(error.contains("nowhere..HEAD"), "{error}");
    let error = range_of(None)?;
    assert!(error.contains("no upstream configured"), "{error}");
    let error = range_of(Some("--all"))?;
    assert!(error.contains("--all"), "{error}");
    Ok(())
}

#[test]
fn a_private_text_is_found_wherever_a_commit_has_it() -> PolicyResult<()> {
    let repository = Repository::new()?;
    let list = "# Names\nHome-Net\n\n  0123456789abcdef0123  \nSOMEBODY@example.org\nCAFE\n";
    let private =
        |line, place| format!("the private text in line {line} of the list is in {place}");
    let author = private(5, "its author or committer");
    repository.commit("alpha: fine", "crates/a/x", "one\ntwo\n")?;
    assert_eq!(repository.others(Some(list))?, [author.as_str()]);
    repository.commit(
        "alpha: use HOME-net",
        "crates/a/home-net.txt",
        "one\ntwo\n+++ three HOME-NET\nand home-net\n",
    )?;
    // Four digits are no key, so their list of bytes is no finding.
    repository.commit(
        "alpha: keep a key",
        "crates/a/key.rs",
        "const KEY: [u8; 10] = [\n    0x01, 0x23, 0x45, 0x67, 0x89,\n    0xAB, 0xCD, 0xEF, 0x01, 0x23,\n];\n[0xCA, 0xFE]\n",
    )?;
    repository.commit(
        "alpha: hold a memory",
        "crates/a/memory.bin",
        b"\0\xFF\nab home-net\0",
    )?;
    let found = repository.others(Some(list))?;
    let found: Vec<_> = found
        .iter()
        .filter(|finding| **finding != author && !finding.contains("changed lines"))
        .collect();
    assert_eq!(
        found,
        [
            &private(2, "its message"),
            &private(2, "the name of a file"),
            &private(2, "crates/a/home-net.txt:3"),
            &private(4, "crates/a/key.rs, as a list of bytes"),
            &private(2, "crates/a/memory.bin:2"),
        ]
    );
    // What goes is not published by this commit.
    repository.commit("alpha: fine again", "crates/a/home-net.txt", "one\n")?;
    assert_eq!(
        repository
            .others(Some(list))?
            .iter()
            .filter(|finding| finding.contains("home-net.txt:"))
            .count(),
        1
    );
    Ok(())
}

#[test]
fn a_setting_of_git_names_the_private_texts() -> PolicyResult<()> {
    let repository = Repository::new()?;
    let texts = || {
        check(&repository.root, &policy(), Some("begin..HEAD"), None)
            .map(|checked| checked.private_texts)
    };
    assert_eq!(texts()?, None);
    repository.git(&["config", "policy.private", ".git/private.txt"])?;
    let error = texts().err().ok_or("a missing list is an error")?;
    assert!(error.to_string().contains("private.txt"), "{error}");
    let list = repository.root.join(".git/private.txt");
    for (contents, reason) in [
        ("# none\n", "it has no text"),
        ("first\nabc\n", "line 2 has fewer than 4 characters"),
    ] {
        fs::write(&list, contents)?;
        let error = texts().err().ok_or("the list has to be refused")?;
        assert!(error.to_string().ends_with(reason), "{error}");
    }
    fs::write(&list, "first\r\nsecond\r\n")?;
    assert_eq!(texts()?, Some(2));
    Ok(())
}

#[test]
fn work_on_other_branches_is_told() -> PolicyResult<()> {
    let repository = Repository::new()?;
    repository.git(&["checkout", "--quiet", "-b", "forgotten"])?;
    repository.commit("alpha: read a file", "crates/a/one", "1\n")?;
    repository.commit("alpha: read two", "crates/a/two", "2\n")?;
    repository.git(&["checkout", "--quiet", "main"])?;
    assert_eq!(
        other_branches(&repository.root)?
            .iter()
            .map(|OtherBranch { name, commits, .. }| (name.as_str(), *commits))
            .collect::<Vec<_>>(),
        [("forgotten", 2)]
    );
    // One of the two changes comes as another commit.
    repository.commit("docs: something else", "README.md", "3\n")?;
    repository.git(&["cherry-pick", "forgotten~1"])?;
    let [OtherBranch { commits: 1, .. }] = other_branches(&repository.root)?.as_slice() else {
        return Err("one commit of the branch is still missing".into());
    };
    // Both changes, folded into one commit: nothing is missing.
    repository.git(&["checkout", "--quiet", "-B", "main", "begin"])?;
    repository.git(&["merge", "--quiet", "--squash", "forgotten"])?;
    repository.git(&["commit", "--quiet", "-m", "alpha: read files"])?;
    repository.commit("docs: something else", "README.md", "3\n")?;
    assert_eq!(other_branches(&repository.root)?, []);
    Ok(())
}
