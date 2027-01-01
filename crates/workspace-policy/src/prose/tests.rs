//! Which lines are broken, where, and which files are checked.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{EM_DASH, MAX_DOCUMENT_LINES, check, comments, markdown, wrap};
use crate::PolicyResult;
use crate::config::Policy;

/// Fill `text` as Markdown with 20 columns, and check that a second time
/// changes nothing more.
fn filled(text: &str) -> (String, Vec<usize>) {
    let (lines, long_lines) = markdown::wrap(&text.lines().collect::<Vec<_>>(), 20);
    let again = markdown::wrap(&lines.iter().map(String::as_str).collect::<Vec<_>>(), 20);
    assert_eq!(
        again,
        (lines.clone(), Vec::new()),
        "a filled text must stay as it is"
    );
    (lines.join("\n"), long_lines)
}

fn stays(text: &str) {
    assert_eq!(
        filled(text),
        (text.to_owned(), Vec::new()),
        "nothing of this may change"
    );
}

#[test]
fn a_paragraph_with_a_long_line_is_filled() {
    assert_eq!(
        filled("one\ntwo three four five six seven\neight\n\nnine\nten"),
        (
            "one two three four\nfive six seven eight\n\nnine\nten".to_owned(),
            vec![2]
        ),
        "only the first paragraph has a line that is too wide"
    );
}

#[test]
fn a_line_as_wide_as_allowed_is_not_too_wide() {
    stays("exactly twenty wide.\nand short");
    assert_eq!(
        filled("this is twenty-one ch.").1,
        [1],
        "one column more is too much"
    );
}

#[test]
fn width_counts_characters_not_bytes() {
    stays("äöüäöüäöü äöüäöüäöü.");
    stays("äöüäöüäöü äöü\nend");
}

#[test]
fn items_and_quotations_keep_their_marks() {
    assert_eq!(
        filled(
            "- one two three four five\n  - six seven eight nine ten\n12. a b c d e f g h i j k"
        )
        .0,
        "- one two three four\n  five\n  - six seven eight\n    nine ten\n12. a b c d e f g h\n    i j k",
        "further lines stand below the text of their item"
    );
    assert_eq!(
        filled("> one two three four five\n> six\n>\n> > seven eight nine ten").0,
        "> one two three four\n> five six\n>\n> > seven eight nine\n> > ten",
        "every line of a quotation has its marks"
    );
    assert_eq!(
        filled("> one two three four five\n> > six").0,
        "> one two three four\n> five\n> > six",
        "a quotation in a quotation has its own lines"
    );
    assert_eq!(
        filled("> [!NOTE]\n> one two three four five").0,
        "> [!NOTE]\n> one two three four\n> five",
        "the kind of a note has its own line"
    );
}

#[test]
fn a_paragraph_in_an_item_keeps_its_indentation() {
    assert_eq!(
        filled("- item\n\n    one two three four five").0,
        "- item\n\n    one two three\n    four five",
        "in a list, four spaces do not begin a code block"
    );
}

#[test]
fn everything_with_a_line_of_its_own_stays() {
    for text in [
        "# A heading that is longer than a line",
        "| a table | that is longer | than a line |\n| --- | --- | --- |",
        "[name]: https://example.com/longer-than-a-line now",
        "[`Name`]: crate::some::path::to::a_name and more",
        "```text\na line of code that is too wide\n```",
        "~~~\n```\na line of code that is too wide\n~~~",
        "- ```sh\n  a line of code that is too wide\n  ```",
        "    a line of code that is too wide",
        "text\n\n    a line of code that is too wide\n\n    another one that is too wide",
        "<img src=\"a\" alt=\"longer than a line\">",
        "<!-- a comment that is longer than a line -->",
        "--- A heading in a comment ---",
        "> [!NOTE]\n> - a list in a quotation is kept",
    ] {
        stays(text);
    }
}

#[test]
fn text_after_a_block_is_filled_again() {
    assert_eq!(
        filled("```\ncode that is wider than a line\n```\none two three four five").0,
        "```\ncode that is wider than a line\n```\none two three four\nfive",
        "the block ends with its fence"
    );
    assert_eq!(
        filled("- item\n\ntext\n\n    code that is wider than a line").0,
        "- item\n\ntext\n\n    code that is wider than a line",
        "text without an indentation ends a list"
    );
}

#[test]
fn text_laid_out_by_hand_stays() {
    stays("Bits of the first byte:\n  7 to 4: the mode, 3 to 0: the step\n  and so on");
    stays("0x00   mode   the mode of the band");
    assert_eq!(
        filled("A sentence.  Another sentence.").0,
        "A sentence. Another\nsentence.",
        "two spaces after a sentence are no columns"
    );
}

#[test]
fn a_code_span_is_not_broken() {
    assert_eq!(
        filled("please see `cargo run -p a` here").0,
        "please see\n`cargo run -p a`\nhere",
        "spaces in a code span are no places to break a line"
    );
    assert_eq!(
        filled("the codes ``a ` b c`` are").0,
        "the codes\n``a ` b c`` are",
        "as many backticks as at its start end a code span"
    );
    assert_eq!(
        filled("ones two `three\nfour` five six seven eight nine").0,
        "ones two\n`three four` five\nsix seven eight nine",
        "a code span can begin in one line and end in the next"
    );
    assert_eq!(
        filled("one two three `four five").0,
        "one two three `four\nfive",
        "a backtick without a second one is a character"
    );
}

#[test]
fn a_link_is_not_broken() {
    assert_eq!(
        filled("please see [two words](b.md) here").0,
        "please see\n[two words](b.md)\nhere",
        "spaces in a link are no places to break a line"
    );
    assert_eq!(
        filled("one [two\nthree](b.md) four five six seven eight").0,
        "one\n[two three](b.md)\nfour five six seven\neight",
        "a link that was broken is put together"
    );
    assert_eq!(
        filled("one [a [b] `]( c`](d.md), two").0,
        "one\n[a [b] `]( c`](d.md),\ntwo",
        "brackets and code in a link do not end it"
    );
    for text in ["one two [three fours] six", "one two [three four](a b)"] {
        let (lines, _) = filled(text);
        assert_eq!(
            lines.lines().next(),
            Some("one two [three"),
            "{text} has no link"
        );
    }
}

#[test]
fn a_word_wider_than_a_line_is_no_finding() {
    stays("https://example.com/longer-than-a-line");
    assert_eq!(
        filled("at https://example.com/longer-than-a-line now"),
        (
            "at\nhttps://example.com/longer-than-a-line\nnow".to_owned(),
            vec![1]
        ),
        "the long word gets a line of its own"
    );
}

#[test]
fn a_hard_line_break_stays() {
    assert_eq!(
        filled("one two three four five  \nsix seven eight nine ten\\\nend").0,
        "one two three four\nfive  \nsix seven eight nine\nten\\\nend",
        "two spaces or a backslash at the end of a line break it"
    );
}

#[test]
fn no_line_begins_with_a_mark_that_means_something_else() {
    for (text, expected) in [
        ("one two three fours - five", "one two three\nfours - five"),
        ("one two three fours # five", "one two three\nfours # five"),
        ("one two three four 5. six", "one two three\nfour 5. six"),
        ("one two three fours > five", "one two three\nfours > five"),
        ("one two three fou --- five", "one two three\nfou --- five"),
        ("one two three fours | five", "one two three\nfours | five"),
        ("one two three four - five", "one two three four -\nfive"),
        (
            "a-word-wider-than-a-line - one",
            "a-word-wider-than-a-line -\none",
        ),
    ] {
        assert_eq!(filled(text).0, expected, "from {text:?}");
    }
}

/// Fill the comments of `source`, and check that a second time changes nothing.
fn comments_filled(source: &str) -> (String, Vec<usize>) {
    let (lines, long_lines) = comments::wrap(source, &source.lines().collect::<Vec<_>>());
    let text = lines.join("\n");
    let again = comments::wrap(&text, &text.lines().collect::<Vec<_>>());
    assert_eq!(
        again,
        (lines, Vec::new()),
        "filled comments must stay as they are"
    );
    (text, long_lines)
}

/// A comment of `columns` columns, in words of nine letters.
fn comment(sigil: &str, columns: usize) -> String {
    let mut text = sigil.to_owned();
    while text.chars().count() + 10 <= columns {
        text.push_str(" ninechars");
    }
    let missing = columns - text.chars().count();
    if missing > 1 {
        text.push(' ');
        text.push_str(&"x".repeat(missing - 1));
    }
    text
}

#[test]
fn the_indentation_of_a_comment_does_not_count() {
    for indentation in ["", "    ", "                "] {
        for sigil in ["//", "///", "//!"] {
            let fits = format!("{indentation}{}", comment(sigil, 80));
            assert_eq!(
                comments_filled(&fits),
                (fits.clone(), Vec::new()),
                "80 columns fit"
            );
            let (text, long_lines) =
                comments_filled(&format!("{indentation}{}", comment(sigil, 82)));
            assert_eq!(long_lines, [1], "82 columns are too wide: {text}");
            assert!(
                text.lines()
                    .all(|line| line.starts_with(&format!("{indentation}{sigil} "))),
                "both lines must be comments of the same kind: {text}"
            );
        }
    }
}

#[test]
fn a_comment_ends_where_code_must_end() {
    let indentation = " ".repeat(40);
    let (text, long_lines) = comments_filled(&format!("{indentation}{}", comment("//", 70)));
    assert_eq!(long_lines, [1], "the line has 110 columns");
    assert!(
        text.lines().all(|line| line.len() <= 100),
        "no line may be wider than code: {text}"
    );
}

#[test]
fn comments_of_two_kinds_are_not_joined() {
    let source = format!("{}\n// end", comment("///", 90));
    let (text, _) = comments_filled(&source);
    assert!(text.ends_with("\n// end"), "{text}");
}

#[test]
fn code_in_a_doc_comment_stays() {
    let code = format!("/// ```\n/// {}\n/// ```", "word ".repeat(30).trim());
    assert_eq!(
        comments_filled(&code),
        (code.clone(), Vec::new()),
        "a code block is no prose"
    );
}

#[test]
fn text_that_only_looks_like_a_comment_stays() {
    let long = comment("//", 120);
    for source in [
        format!("let a = \"\n{long}\n\";"),
        format!("let a = \"\\\"\n{long}\n\";"),
        format!("let a = \"\\\n{long}\n\";"),
        format!("let a = r\"\\\n{long}\n\";"),
        format!("let a = r#\"\"\n{long}\n\"#;"),
        format!("let a = br##\"\"#\n{long}\n\"##;"),
        format!("/*\n{long}\n*/"),
        format!("/* /* */\n{long}\n*/"),
        format!("let a = '\"'; let b = \"\n{long}\n\";"),
        format!("let a = '\\''; let b = \"\n{long}\n\";"),
        format!("let a = 1; {long}"),
        long.replacen("// ", "//", 1),
    ] {
        assert_eq!(
            comments_filled(&source),
            (source.clone(), Vec::new()),
            "this is no comment with a line of its own"
        );
    }
}

#[test]
fn a_comment_after_a_text_is_found() {
    let long = comment("//", 120);
    for before in [
        "let a = \"b // c\";",
        "let a = r\"\\\";",
        "let a = r#\"\"\"#;",
        "let a = '\"';",
        "let a = b'\\'';",
        "let a = '\\u{22}';",
        "fn a<'a>(b: &'a str) {}",
        "let bar = \"/*\";",
        "/* /* */ */",
        "// it's \"open",
    ] {
        assert_eq!(
            comments_filled(&format!("{before}\n\n{long}")).1,
            [3],
            "after {before:?}, line 3 is a comment"
        );
    }
}

static NEXT_PROJECT: AtomicUsize = AtomicUsize::new(0);

/// A new directory with a Git repository in it.
struct Project {
    root: PathBuf,
}

impl Project {
    fn new() -> PolicyResult<Self> {
        let project = Self {
            root: std::env::temp_dir().join(format!(
                "kenwood-prose-{}-{}",
                std::process::id(),
                NEXT_PROJECT.fetch_add(1, Ordering::Relaxed)
            )),
        };
        fs::create_dir(&project.root)?;
        let status = Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&project.root)
            .status()?;
        assert!(status.success(), "git must create a repository: {status}");
        Ok(project)
    }

    fn write(&self, path: &str, text: &str) -> PolicyResult<()> {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().ok_or("the file needs a directory")?)?;
        fs::write(path, text)?;
        Ok(())
    }

    fn read(&self, path: &str) -> PolicyResult<String> {
        Ok(fs::read_to_string(self.root.join(path))?)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.root);
    }
}

const fn policy(generated: Vec<PathBuf>) -> Policy {
    Policy {
        packages: Vec::new(),
        fuzz: std::collections::BTreeSet::new(),
        generated,
        deviations: Vec::new(),
        commits: None,
    }
}

fn rejected(root: &Path, policy: &Policy) -> PolicyResult<String> {
    let error = check(root, policy, &[])
        .err()
        .ok_or("the check must find something")?;
    Ok(error.to_string())
}

#[test]
fn wrap_repairs_what_check_finds() -> PolicyResult<()> {
    let project = Project::new()?;
    let policy = policy(Vec::new());
    let long = comment("Text", 100);
    project.write("README.md", &format!("# Title\n\n{long}\n"))?;
    project.write(
        "src/lib.rs",
        &format!("{}\nfn a() {{}}\n", comment("//", 100)),
    )?;
    project.write("src/fine.rs", "// Short.\n")?;
    let findings = rejected(&project.root, &policy)?;
    assert!(
        findings.starts_with(
            "2 findings in the prose\n\
             README.md:3: wider than 80 columns\n\
             src/lib.rs:1: wider than 80 columns\n"
        ) && findings.contains("wrap")
            && findings.lines().count() == 4,
        "two findings and one advice: {findings}"
    );
    assert_eq!(
        wrap(&project.root, &policy, &[])?,
        [PathBuf::from("README.md"), PathBuf::from("src/lib.rs")],
        "only the files with a long line change"
    );
    assert_eq!(
        check(&project.root, &policy, &[])?,
        3,
        "all files are fine now"
    );
    assert!(
        wrap(&project.root, &policy, &[])?.is_empty(),
        "nothing is left to change"
    );
    Ok(())
}

#[test]
fn named_files_and_folders_are_read_alone() -> PolicyResult<()> {
    let project = Project::new()?;
    let policy = policy(Vec::new());
    let long = comment("Text", 100);
    for path in ["one/a.md", "one/b.md", "one.md", "two.md"] {
        project.write(path, &long)?;
    }
    project.write("one/c.md", "[A file that is not read](../one.md)\n")?;
    let paths = ["one", "two.md"].map(PathBuf::from);
    assert_eq!(
        wrap(&project.root, &policy, &paths)?,
        ["one/a.md", "one/b.md", "two.md"].map(PathBuf::from),
        "the folder and the file, not the file with a similar name"
    );
    assert_eq!(
        check(&project.root, &policy, &paths)?,
        4,
        "one.md is not read"
    );
    let missing = check(&project.root, &policy, &["three".into()]);
    assert!(
        matches!(&missing, Err(error) if error.to_string() == "three does not exist"),
        "{missing:?}"
    );
    Ok(())
}

#[test]
fn a_document_has_a_highest_number_of_lines() -> PolicyResult<()> {
    let project = Project::new()?;
    let policy = policy(Vec::new());
    project.write("README.md", &"line\n".repeat(MAX_DOCUMENT_LINES))?;
    project.write("src/lib.rs", &"// line\n".repeat(MAX_DOCUMENT_LINES + 1))?;
    assert_eq!(
        check(&project.root, &policy, &[])?,
        2,
        "source has no limit"
    );
    project.write("README.md", &"line\n".repeat(MAX_DOCUMENT_LINES + 1))?;
    let findings = rejected(&project.root, &policy)?;
    assert!(
        findings.contains("\nREADME.md:501: a Markdown file has at most 500 lines\n"),
        "{findings}"
    );
    Ok(())
}

#[test]
fn a_link_leads_to_a_file_or_a_heading() -> PolicyResult<()> {
    let project = Project::new()?;
    let policy = policy(Vec::new());
    let repository = env!("CARGO_PKG_REPOSITORY");
    project.write(".gitignore", "/private.md\n")?;
    project.write("private.md", "# Notes\n")?;
    project.write(
        "guide/start.md",
        "# Start here\n\n## `run` it, twice\n\n## `run` it, twice\n\n\
         ```sh\n# In code\n[a](none.md)\n```\n\nNot a heading\n\n Indented\n\n\
         [Back](../README.md#top), [this](start.md) and [`cards`](../data/b.bin#1)\n",
    )?;
    project.write("data/b.bin", "")?;
    let good = [
        "[a](guide/start.md) and [`b`](guide/)",
        "[a](./data/../guide/start.md#start-here)",
        "[a](guide/start.md#run-it-twice)",
        "[a](guide/start.md#run-it-twice-1)",
        "[a](#top \"The start\")",
        "[a](<guide/start.md>) and <img src=\"data/b.bin\">",
        "`[a](none.md)`",
        "[a](https://example.org/none.md)",
        "[a](mailto:none@example.org)",
        "[a](crate::none) and [b](None)",
        "[a]: guide/start.md",
        &format!("[a]({repository}/tree/main/guide)"),
        &format!("[a]({repository}/blob/main/README.md#top)"),
        &format!("[a]({repository}/issues/none.md)"),
    ];
    project.write("README.md", &format!("# Top\n{}\n", good.join("\n\n")))?;
    assert_eq!(check(&project.root, &policy, &[])?, 4, "all links are fine");
    let broken = [
        "[a](none.md)",
        "[a](README.md) and [b](start.md)",
        "[a](../README.md)",
        "[a](guide/none/)",
        "[a](guide/start.md#none)",
        "[a](guide/start.md#in-code)",
        "[a](guide/start.md#a-heading)",
        "[a](guide/start.md#indented)",
        "[a](guide/start.md#run-it-twice-2)",
        "[a](#none)",
        "[a](private.md)",
        "[a](<none.md>)",
        "<a href=\"none.md\">a</a>",
        "<img src=\"none.png\">",
        "[a]: none.md",
        &format!("[a]({repository}/blob/main/none.md)"),
        &format!("[a]({repository}/tree/main/none)"),
    ];
    project.write("README.md", &format!("# Top\n{}\n", broken.join("\n")))?;
    let findings = rejected(&project.root, &policy)?;
    let lines: Vec<String> = (2..)
        .zip(broken)
        .map(|(line, _)| {
            format!("README.md:{line}: a link to a file or a heading that does not exist\n")
        })
        .collect();
    assert!(
        findings.contains(&lines.concat()) && findings.lines().count() == broken.len() + 2,
        "one finding for each link, and nothing else: {findings}"
    );
    Ok(())
}

#[test]
fn an_em_dash_is_found_in_every_text() -> PolicyResult<()> {
    let project = Project::new()?;
    let policy = policy(Vec::new());
    project.write("a.toml", &format!("# one\n# two {EM_DASH} three\n"))?;
    project.write("b.rs", &format!("const A: &str = \"{EM_DASH}\";\n"))?;
    project.write("c.md", "An en dash \u{2013} and a hyphen - are fine.\n")?;
    fs::write(
        project.root.join("d.bin"),
        [&[0xFF][..], EM_DASH.to_string().as_bytes()].concat(),
    )?;
    let findings = rejected(&project.root, &policy)?;
    assert!(
        findings.contains("\na.toml:2: em dash (U+2014)\nb.rs:1: em dash (U+2014)\n")
            && findings.lines().count() == 4,
        "two findings and one advice: {findings}"
    );
    Ok(())
}

#[test]
fn generated_ignored_and_deleted_files_are_left_alone() -> PolicyResult<()> {
    let project = Project::new()?;
    let policy = policy(vec!["src/made.rs".into(), "fixtures".into()]);
    let long = format!("{}\n// {EM_DASH}\n", comment("//", 100));
    project.write(".gitignore", "/notes.md\n")?;
    for path in ["notes.md", "src/made.rs", "fixtures/a.rs", "gone.rs"] {
        project.write(path, &long)?;
    }
    let status = Command::new("git")
        .args(["add", "gone.rs"])
        .current_dir(&project.root)
        .status()?;
    assert!(status.success(), "git must take the file: {status}");
    fs::remove_file(project.root.join("gone.rs"))?;
    assert_eq!(
        check(&project.root, &policy, &[])?,
        1,
        ".gitignore alone is left"
    );
    assert!(
        wrap(&project.root, &policy, &[])?.is_empty(),
        "no file is left to change"
    );
    assert_eq!(project.read("notes.md")?, long, "an ignored file stays");
    Ok(())
}

#[test]
fn the_line_ends_of_windows_stay() -> PolicyResult<()> {
    let project = Project::new()?;
    let policy = policy(Vec::new());
    project.write("a.md", &format!("{}\r\nend\r\n", comment("Text", 100)))?;
    assert_eq!(
        wrap(&project.root, &policy, &[])?,
        [PathBuf::from("a.md")],
        "the file has a long line"
    );
    let text = project.read("a.md")?;
    assert!(
        text.ends_with(" end\r\n") && text.matches('\n').count() == text.matches("\r\n").count(),
        "{text:?}"
    );
    Ok(())
}

/// The folder for temporary files can lie in another checkout. Git finds that
/// one from a folder without `.git`, but not from one with a broken `.git`.
#[test]
fn a_broken_checkout_is_an_error() -> PolicyResult<()> {
    let project = Project::new()?;
    let git = project.root.join(".git");
    fs::remove_dir_all(&git)?;
    fs::write(git, "gitdir: missing\n")?;
    let error = rejected(&project.root, &policy(Vec::new()))?;
    assert!(error.contains("git cannot list the files"), "{error}");
    Ok(())
}
