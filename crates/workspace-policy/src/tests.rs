use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use clap::Parser as _;
use toml::{Table, Value};

use crate::{Arguments, Operation, PolicyResult, commands, config, verify};

const ROOT_MANIFEST: &str = r#"
[workspace]
members = ["alpha"]

[workspace.lints.rust]
unsafe_code = "forbid"
missing_docs = "deny"

[workspace.lints.clippy]
all = { level = "deny", priority = -1 }
pedantic = { level = "deny", priority = -1 }
nursery = { level = "deny", priority = -1 }
cargo = { level = "deny", priority = -1 }
"#;
const MEMBER_MANIFEST: &str = r#"
[package]
name = "alpha"
version = "0.1.0"

[lints]
workspace = true
"#;
const POLICY: &str = r#"
version = 1
fuzz = []

[[packages]]
name = "alpha"
path = "alpha"
"#;
static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> PolicyResult<Self> {
        let root = std::env::temp_dir().join(format!(
            "kenwood-policy-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        let fixture = Self { root };
        fs::create_dir(fixture.root.join(".config"))?;
        fs::create_dir_all(fixture.root.join("alpha/src"))?;
        fixture.write("Cargo.toml", ROOT_MANIFEST)?;
        fixture.write("alpha/Cargo.toml", MEMBER_MANIFEST)?;
        fixture.write(".config/rust-policy.toml", POLICY)?;
        Ok(fixture)
    }

    /// A workspace in which `alpha` and `beta` depend on nothing yet.
    fn with_beta() -> PolicyResult<Self> {
        let fixture = Self::new()?;
        fs::create_dir_all(fixture.root.join("beta/src"))?;
        fixture.write(
            "Cargo.toml",
            &ROOT_MANIFEST.replace(r#"["alpha"]"#, r#"["alpha", "beta"]"#),
        )?;
        fixture.write("beta/Cargo.toml", &MEMBER_MANIFEST.replace("alpha", "beta"))?;
        fixture.list("")?;
        Ok(fixture)
    }

    /// Write the policy with these lines in the entry of `alpha`.
    fn list(&self, lines: &str) -> PolicyResult<()> {
        self.write(
            ".config/rust-policy.toml",
            &format!("{POLICY}{lines}\n\n[[packages]]\nname = \"beta\"\npath = \"beta\"\n"),
        )
    }

    /// Write the manifest of `alpha` with these lines after its lints.
    fn depend(&self, lines: &str) -> PolicyResult<()> {
        self.write("alpha/Cargo.toml", &format!("{MEMBER_MANIFEST}\n{lines}\n"))
    }

    fn write(&self, path: &str, source: &str) -> PolicyResult<()> {
        fs::write(self.root.join(path), source)?;
        Ok(())
    }

    fn check(&self) -> PolicyResult<()> {
        verify::check(&self.root, &config::Policy::read(&self.root)?)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.root);
    }
}

fn rejects(result: PolicyResult<()>, diagnostic: &str) -> PolicyResult<()> {
    let error = result.err().ok_or("policy accepted an invalid fixture")?;
    assert!(
        error.to_string().contains(diagnostic),
        "expected {diagnostic:?}, received {error}"
    );
    Ok(())
}

fn restated_member(missing_docs: Option<&str>) -> PolicyResult<String> {
    let baseline = ROOT_MANIFEST.parse::<Table>()?;
    let mut lints = baseline
        .get("workspace")
        .and_then(|workspace| workspace.get("lints"))
        .and_then(Value::as_table)
        .ok_or("fixture root needs lint tables")?
        .clone();
    let rust = lints
        .get_mut("rust")
        .and_then(Value::as_table_mut)
        .ok_or("fixture root needs Rust lints")?;
    match missing_docs {
        Some(level) => {
            let _previous = rust.insert("missing_docs".to_owned(), Value::String(level.to_owned()));
        }
        None => {
            let _previous = rust.remove("missing_docs");
        }
    }
    let mut member = MEMBER_MANIFEST.parse::<Table>()?;
    let _previous = member.insert("lints".to_owned(), Value::Table(lints));
    Ok(format!(
        r"# KNOWN DIVERGENCE FROM WORKSPACE: fixture.
{}",
        toml::to_string(&member)?
    ))
}

fn restated_lint(group: &str, lint: &str, setting: Option<&str>) -> PolicyResult<String> {
    let mut member = restated_member(Some("deny"))?.parse::<Table>()?;
    let entries = member
        .get_mut("lints")
        .and_then(|lints| lints.get_mut(group))
        .and_then(Value::as_table_mut)
        .ok_or("fixture needs its lint group")?;
    if let Some(setting) = setting {
        let _previous = entries.insert(lint.to_owned(), Value::String(setting.to_owned()));
    } else {
        let _previous = entries.remove(lint);
    }
    Ok(format!(
        "# KNOWN DIVERGENCE FROM WORKSPACE: fixture.\n{}",
        toml::to_string(&member)?
    ))
}

fn document_deviation(fixture: &Fixture, group: &str, lint: &str, level: &str) -> PolicyResult<()> {
    fixture.write(
        ".config/rust-policy.toml",
        &format!(
            r#"{POLICY}
[[deviations]]
package = "alpha"
group = "{group}"
lint = "{lint}"
level = "{level}"
reason = "Fixture deviation."
"#
        ),
    )
}

fn rejects_documented_clippy_weakening(lint: &str) -> PolicyResult<()> {
    for setting in [Some("allow"), Some("warn"), Some("force-warn"), None] {
        let fixture = Fixture::new()?;
        fixture.check()?;
        fixture.write("alpha/Cargo.toml", &restated_lint("clippy", lint, setting)?)?;
        document_deviation(&fixture, "clippy", lint, setting.unwrap_or("omitted"))?;
        rejects(
            fixture.check(),
            &format!("alpha must set clippy::{lint} to deny or forbid"),
        )?;
    }
    Ok(())
}

#[test]
fn documented_clippy_all_exception_cannot_weaken_the_group() -> PolicyResult<()> {
    rejects_documented_clippy_weakening("all")
}

#[test]
fn documented_clippy_pedantic_exception_cannot_weaken_the_group() -> PolicyResult<()> {
    rejects_documented_clippy_weakening("pedantic")
}

#[test]
fn documented_clippy_nursery_exception_cannot_weaken_the_group() -> PolicyResult<()> {
    rejects_documented_clippy_weakening("nursery")
}

#[test]
fn documented_clippy_cargo_exception_cannot_weaken_the_group() -> PolicyResult<()> {
    rejects_documented_clippy_weakening("cargo")
}

#[test]
fn documented_forbid_strengthening_preserves_mandatory_clippy_groups() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    for lint in ["all", "pedantic", "nursery", "cargo"] {
        fixture.write(
            "alpha/Cargo.toml",
            &restated_lint("clippy", lint, Some("forbid"))?,
        )?;
        document_deviation(&fixture, "clippy", lint, "forbid")?;
        fixture.check()?;
    }
    Ok(())
}

#[test]
fn documented_native_unsafe_exception_preserves_mandatory_clippy_groups() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    fixture.write(
        "alpha/Cargo.toml",
        &restated_lint("rust", "unsafe_code", Some("deny"))?,
    )?;
    document_deviation(&fixture, "rust", "unsafe_code", "deny")?;
    fixture.check()
}

#[test]
fn omitted_member_fails_after_complete_inventory_passes() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    let mut manifest = ROOT_MANIFEST.parse::<Table>()?;
    let workspace = manifest
        .get_mut("workspace")
        .and_then(Value::as_table_mut)
        .ok_or("fixture needs a workspace table")?;
    let members = ["alpha", "beta"]
        .into_iter()
        .map(|name| Value::String(name.to_owned()))
        .collect();
    let _previous = workspace.insert("members".to_owned(), Value::Array(members));
    fixture.write("Cargo.toml", &toml::to_string(&manifest)?)?;
    rejects(fixture.check(), "workspace member inventory differs")
}

#[test]
fn inherited_lints_cannot_accept_a_weakened_root_policy() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    for (group, lint) in [
        ("rust", "unsafe_code"),
        ("clippy", "all"),
        ("clippy", "pedantic"),
        ("clippy", "nursery"),
        ("clippy", "cargo"),
    ] {
        let mut manifest = ROOT_MANIFEST.parse::<Table>()?;
        let entries = manifest
            .get_mut("workspace")
            .and_then(|workspace| workspace.get_mut("lints"))
            .and_then(|lints| lints.get_mut(group))
            .and_then(Value::as_table_mut)
            .ok_or("fixture needs its root lint group")?;
        let _previous = entries.insert(lint.to_owned(), Value::String("allow".to_owned()));
        fixture.write("Cargo.toml", &toml::to_string(&manifest)?)?;
        rejects(
            fixture.check(),
            &format!("workspace root must set {group}::{lint}"),
        )?;
    }
    Ok(())
}

#[test]
fn changed_lint_requires_its_exact_documented_level() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    fixture.write("alpha/Cargo.toml", &restated_member(Some("warn"))?)?;
    rejects(fixture.check(), "effective warn")?;
    fixture.write(
        ".config/rust-policy.toml",
        &format!(
            r#"{POLICY}
[[deviations]]
package = "alpha"
group = "rust"
lint = "missing_docs"
level = "warn"
reason = "Fixture deviation."
"#
        ),
    )?;
    fixture.check()?;
    fixture.write("alpha/Cargo.toml", &restated_member(Some("allow"))?)?;
    rejects(fixture.check(), "effective allow")
}

#[test]
fn omitted_lint_needs_an_explicit_omission_exception() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    fixture.write("alpha/Cargo.toml", &restated_member(None)?)?;
    rejects(fixture.check(), "effective omitted")?;
    fixture.write(
        ".config/rust-policy.toml",
        &format!(
            r#"{POLICY}
[[deviations]]
package = "alpha"
group = "rust"
lint = "missing_docs"
level = "omitted"
reason = "Fixture omission."
"#
        ),
    )?;
    fixture.check()
}

#[test]
fn unused_lint_exception_fails() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    fixture.write(
        ".config/rust-policy.toml",
        &format!(
            r#"{POLICY}
[[deviations]]
package = "alpha"
group = "rust"
lint = "missing_docs"
level = "warn"
reason = "Stale fixture exception."
"#
        ),
    )?;
    rejects(fixture.check(), "unused lint deviation")
}

#[test]
fn restated_lints_need_the_manifest_header() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    fixture.write(
        "alpha/Cargo.toml",
        r#"
[package]
name = "alpha"

[lints.rust]
missing_docs = "deny"
"#,
    )?;
    rejects(fixture.check(), "without KNOWN DIVERGENCE")
}

#[test]
fn policy_accepts_inventory_without_review_documents() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    assert!(
        !fixture.root.join("local-notes.md").exists(),
        "the fresh fixture must contain no root audit document"
    );
    assert!(
        !fixture.root.join("alpha/local-notes.md").exists(),
        "the fresh fixture must contain no package audit document"
    );
    fixture.check()
}

#[test]
fn local_review_documents_cannot_change_manifest_enforcement() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.write("local-notes.md", "Unstructured local notes.\n")?;
    fixture.write("alpha/local-notes.md", "Incomplete local notes.\n")?;
    fixture.check()?;
    fixture.write("local-notes.md", "| alpha | all requirements satisfied |\n")?;
    fixture.write("alpha/Cargo.toml", &restated_member(Some("allow"))?)?;
    rejects(fixture.check(), "effective allow")
}

#[test]
fn removed_report_and_audit_fields_are_rejected() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    let mut policy = POLICY.parse::<Table>()?;
    let _previous = policy.insert(
        "report".to_owned(),
        Value::String("local-notes.md".to_owned()),
    );
    fixture.write(".config/rust-policy.toml", &toml::to_string(&policy)?)?;
    rejects(
        config::Policy::read(&fixture.root).map(|_| ()),
        "unknown policy field report",
    )?;
    let mut policy = POLICY.parse::<Table>()?;
    let package = policy
        .get_mut("packages")
        .and_then(Value::as_array_mut)
        .and_then(|packages| packages.first_mut())
        .and_then(Value::as_table_mut)
        .ok_or("fixture needs a package")?;
    let _previous = package.insert("audit".to_owned(), Value::String("reviewed".to_owned()));
    fixture.write(".config/rust-policy.toml", &toml::to_string(&policy)?)?;
    rejects(
        config::Policy::read(&fixture.root).map(|_| ()),
        "unknown policy field audit",
    )
}

#[test]
fn source_archive_detects_unlisted_fuzz_workspace() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    fs::create_dir(fixture.root.join("alpha/fuzz"))?;
    fixture.write(
        "alpha/fuzz/Cargo.toml",
        r"
[workspace]
",
    )?;
    rejects(fixture.check(), "fuzz manifest inventory differs")
}

#[test]
fn standalone_fuzz_lints_require_exact_policy_and_inheritance() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fs::create_dir(fixture.root.join("alpha/fuzz"))?;
    let mut policy = POLICY.parse::<Table>()?;
    let mut record = Table::new();
    let _previous = record.insert(
        "manifest".to_owned(),
        Value::String("alpha/fuzz/Cargo.toml".to_owned()),
    );
    let _previous = policy.insert("fuzz".to_owned(), Value::Array(vec![Value::Table(record)]));
    fixture.write(".config/rust-policy.toml", &toml::to_string(&policy)?)?;
    let baseline = ROOT_MANIFEST.parse::<Table>()?;
    let defaults = baseline
        .get("workspace")
        .and_then(|workspace| workspace.get("lints"))
        .ok_or("fixture needs root lint tables")?
        .clone();
    let mut fuzz = MEMBER_MANIFEST.parse::<Table>()?;
    let mut workspace = Table::new();
    let _previous = workspace.insert("lints".to_owned(), defaults);
    let _previous = fuzz.insert("workspace".to_owned(), Value::Table(workspace));
    fixture.write("alpha/fuzz/Cargo.toml", &toml::to_string(&fuzz)?)?;
    fixture.check()?;

    let mut weakened = fuzz.clone();
    let entries = weakened
        .get_mut("workspace")
        .and_then(|workspace| workspace.get_mut("lints"))
        .and_then(|lints| lints.get_mut("clippy"))
        .and_then(Value::as_table_mut)
        .ok_or("fixture needs Clippy lints")?;
    let _previous = entries.remove("pedantic");
    fixture.write("alpha/fuzz/Cargo.toml", &toml::to_string(&weakened)?)?;
    rejects(fixture.check(), "clippy::pedantic differs")?;

    let _previous = fuzz.remove("lints");
    fixture.write("alpha/fuzz/Cargo.toml", &toml::to_string(&fuzz)?)?;
    rejects(fixture.check(), "needs inherited lint tables")
}

#[test]
fn arguments_name_the_root_and_the_files() -> PolicyResult<()> {
    let line = "workspace-policy wrap aprs --root project README.md";
    let arguments = Arguments::try_parse_from(line.split(' '))?;
    assert_eq!(arguments.root, PathBuf::from("project"));
    let Operation::Wrap { paths } = arguments.operation else {
        return Err("the command is `wrap`".into());
    };
    assert_eq!(paths, [PathBuf::from("aprs"), PathBuf::from("README.md")]);
    Ok(())
}

#[test]
fn generated_files_are_named_by_portable_paths() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    let generated = |paths: &str| POLICY.replace("fuzz = []", &format!("generated = {paths}"));
    fixture.write(
        ".config/rust-policy.toml",
        &generated(r#"["alpha/src/made.rs", "alpha/fixtures"]"#),
    )?;
    fixture.check()?;
    assert_eq!(
        config::Policy::read(&fixture.root)?.generated,
        [
            PathBuf::from("alpha/src/made.rs"),
            PathBuf::from("alpha/fixtures")
        ],
        "the paths stand as they are written"
    );
    for (paths, diagnostic) in [
        (r#"["../outside"]"#, "portable relative path"),
        ("[1]", "must be a string"),
        (r#""alpha""#, "must be an array"),
    ] {
        fixture.write(".config/rust-policy.toml", &generated(paths))?;
        rejects(config::Policy::read(&fixture.root).map(|_| ()), diagnostic)?;
    }
    Ok(())
}

/// The policy of the fixture with these feature sets for its package.
fn with_features(sets: &str) -> String {
    format!("{POLICY}features = {sets}\n")
}

#[test]
fn each_feature_set_is_linted_and_tested_after_the_default_one() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.write(
        "alpha/Cargo.toml",
        &format!("{MEMBER_MANIFEST}\n[features]\none = []\ntwo = []\n"),
    )?;
    fixture.write(
        ".config/rust-policy.toml",
        &with_features(
            r#"["--no-default-features", "--no-default-features --features one,two", "--all-features"]"#,
        ),
    )?;
    fixture.check()?;
    let policy = config::Policy::read(&fixture.root)?;
    let packages = policy.select(&["alpha".to_owned()])?;
    let run = |target| -> Vec<_> {
        packages
            .iter()
            .flat_map(|package| commands(package, target))
            .map(|command| command.join(" "))
            .collect()
    };
    assert_eq!(
        run(Some("x86_64-pc-windows-gnu")),
        [
            "clippy --all-targets --target x86_64-pc-windows-gnu -- -D warnings",
            "clippy --all-targets --target x86_64-pc-windows-gnu --no-default-features -- -D warnings",
            "clippy --all-targets --target x86_64-pc-windows-gnu --no-default-features --features one,two -- -D warnings",
            "clippy --all-targets --target x86_64-pc-windows-gnu --all-features -- -D warnings",
        ],
        "no test runs for another system"
    );
    assert_eq!(
        run(None),
        [
            "clippy --all-targets -- -D warnings",
            "test --no-fail-fast",
            "clippy --all-targets --no-default-features -- -D warnings",
            "test --no-fail-fast --no-default-features",
            "clippy --all-targets --no-default-features --features one,two -- -D warnings",
            "test --no-fail-fast --no-default-features --features one,two",
            "clippy --all-targets --all-features -- -D warnings",
            "test --no-fail-fast --all-features",
        ],
        "all sets in their order"
    );
    rejects(
        policy.select(&["beta".to_owned()]).map(|_| ()),
        "no package beta in the workspace",
    )
}

#[test]
fn a_feature_set_has_the_words_of_cargo_and_defined_features() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    for (sets, diagnostic) in [
        (r#"["--workspace"]"#, r#"unknown feature set "--workspace""#),
        (r#"["--features"]"#, "unknown feature set"),
        (r#"["--features --all-features"]"#, "unknown feature set"),
        (r#"["--features one,"]"#, "unknown feature set"),
        (
            r#"["--all-features --features one"]"#,
            "unknown feature set",
        ),
        (r#"[""]"#, "unknown feature set"),
        ("[1]", "must be a string"),
        (
            r#"["--all-features", "--all-features"]"#,
            "duplicate feature set --all-features",
        ),
    ] {
        fixture.write(".config/rust-policy.toml", &with_features(sets))?;
        rejects(config::Policy::read(&fixture.root).map(|_| ()), diagnostic)?;
    }
    fixture.write(
        ".config/rust-policy.toml",
        &with_features(r#"["--features one"]"#),
    )?;
    rejects(fixture.check(), "alpha has no feature one")
}

#[test]
fn the_rules_for_commits_name_what_exists() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    let with_rules = |rules: &str| {
        fixture.write(
            ".config/rust-policy.toml",
            &format!("{POLICY}\n[commits]\n{rules}\n"),
        )
    };
    assert_eq!(config::Policy::read(&fixture.root)?.commits, None);
    with_rules(
        r#"fewest_lines = 7
tiny_lines = 7
scopes = ["docs"]
folders = { app = "alpha" }
shared = ["alpha/Cargo.toml"]"#,
    )?;
    fixture.check()?;
    assert_eq!(
        config::Policy::read(&fixture.root)?.commits,
        Some(config::CommitRules {
            fewest_lines: 7,
            tiny_lines: 7,
            scopes: ["docs".to_owned()].into(),
            folders: [("app".to_owned(), PathBuf::from("alpha"))].into(),
            shared: [PathBuf::from("alpha/Cargo.toml")].into(),
        })
    );
    for (rules, diagnostic) in [
        ("tiny_lines = 1", "fewest_lines must be a number of lines"),
        (
            "fewest_lines = -1",
            "fewest_lines must be a number of lines",
        ),
        ("fewest_lines = 1", "tiny_lines must be a number of lines"),
        (
            "fewest_lines = 1\ntiny_lines = 2",
            "tiny_lines is more than fewest_lines",
        ),
        ("most = 2", "unknown policy field most"),
    ] {
        with_rules(rules)?;
        rejects(config::Policy::read(&fixture.root).map(|_| ()), diagnostic)?;
    }
    let with_lines =
        |rules: &str| with_rules(&format!("fewest_lines = 1\ntiny_lines = 1\n{rules}"));
    for (rules, diagnostic) in [
        ("scopes = [1]", "a scope must be a string"),
        ("scopes = [\"a\", \"a\"]", "duplicate scope a"),
        ("folders = { app = \"../app\" }", "portable relative path"),
        ("shared = [\"a\", \"a\"]", "duplicate shared path"),
    ] {
        with_lines(rules)?;
        rejects(config::Policy::read(&fixture.root).map(|_| ()), diagnostic)?;
    }
    for rules in ["folders = { app = \"gone\" }", "shared = [\"gone\"]"] {
        with_lines(rules)?;
        rejects(fixture.check(), "commits names gone, which does not exist")?;
    }
    Ok(())
}

#[test]
fn a_package_uses_exactly_the_packages_of_its_entry() -> PolicyResult<()> {
    let fixture = Fixture::with_beta()?;
    fixture.check()?;
    let missing = "alpha depends on beta, which its `uses` in the policy file does not list";
    let unused = "alpha does not depend on beta, which its `uses` in the policy file lists";
    for dependency in [
        "[dependencies]\nbeta = { path = \"../beta\" }",
        "[dependencies]\nother = { package = \"beta\", path = \"../beta\" }",
        "[dependencies.beta]\npath = \"../beta\"\noptional = true",
        "[build-dependencies]\nbeta = { path = \"../beta\" }",
        "[target.'cfg(unix)'.dependencies]\nbeta = { path = \"../beta\" }",
        // The tests may use what the package itself uses.
        "[dependencies]\nbeta.path = \"../beta\"\n[dev-dependencies]\nbeta.path = \"../beta\"",
    ] {
        fixture.list("")?;
        fixture.depend(dependency)?;
        rejects(fixture.check(), missing)?;
        fixture.list("uses = [\"beta\"]")?;
        fixture.check()?;
        fixture.depend("[dependencies]\ntoml = \"1\"")?;
        rejects(fixture.check(), unused)?;
    }
    Ok(())
}

#[test]
fn packages_of_the_tests_have_a_list_of_their_own() -> PolicyResult<()> {
    let fixture = Fixture::with_beta()?;
    fixture.depend("[dev-dependencies]\nbeta = { path = \"../beta\" }")?;
    rejects(
        fixture.check(),
        "alpha depends on beta, which its `tests_use` in the policy file does not list",
    )?;
    fixture.list("uses = [\"beta\"]")?;
    rejects(fixture.check(), "which its `uses` in the policy file lists")?;
    fixture.list("tests_use = [\"beta\"]")?;
    fixture.check()
}

#[test]
fn a_list_of_used_packages_is_sorted() -> PolicyResult<()> {
    let fixture = Fixture::with_beta()?;
    for (list, diagnostic) in [
        (r#"["beta", "alpha"]"#, "uses must be sorted"),
        (r#"["beta", "beta"]"#, "uses must be sorted"),
        ("[1]", "a used package must be a string"),
        (r#""beta""#, "uses must be an array"),
    ] {
        fixture.list(&format!("uses = {list}"))?;
        rejects(config::Policy::read(&fixture.root).map(|_| ()), diagnostic)?;
    }
    Ok(())
}

#[test]
fn no_package_hands_out_the_items_of_another() -> PolicyResult<()> {
    let fixture = Fixture::with_beta()?;
    fs::create_dir(fixture.root.join("alpha/src/inner"))?;
    let path = PathBuf::from("alpha")
        .join("src")
        .join("inner")
        .join("mod.rs");
    let source = "use beta::Item;\n\npub use beta::Other;\n";
    fixture.write("alpha/src/inner/mod.rs", source)?;
    rejects(
        fixture.check(),
        &format!(
            "{}:3: `pub use` of beta; its users import it from there",
            path.display()
        ),
    )?;
    // The name in the source is that of the library.
    let manifest = MEMBER_MANIFEST.replace("alpha", "beta");
    fixture.write(
        "beta/Cargo.toml",
        &format!("{manifest}\n[lib]\nname = \"gamma\"\n"),
    )?;
    fixture.check()?;
    fixture.write("alpha/src/inner/mod.rs", &source.replace("beta", "gamma"))?;
    rejects(fixture.check(), ":3: `pub use` of gamma")
}

#[test]
fn an_unreadable_file_is_named() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    let manifest = fixture.root.join("alpha").join("Cargo.toml");
    let name = manifest.display().to_string();
    fixture.write("alpha/Cargo.toml", "[package")?;
    rejects(fixture.check(), &name)?;
    fs::remove_file(&manifest)?;
    rejects(fixture.check(), &name)
}

#[test]
fn readme_commands_parse() -> Result<(), String> {
    cli_console::testing::parse_commands::<Arguments>(include_str!("../README.md")).map(drop)
}

#[test]
fn policy_rejects_unknown_fields_and_parent_paths() -> PolicyResult<()> {
    let fixture = Fixture::new()?;
    fixture.check()?;
    fixture.write(
        ".config/rust-policy.toml",
        &format!(
            r"{POLICY}
typo = true
"
        ),
    )?;
    rejects(
        config::Policy::read(&fixture.root).map(|_| ()),
        "unknown policy field",
    )?;
    rejects(
        config::relative_path("../outside").map(|_| ()),
        "portable relative path",
    )
}
