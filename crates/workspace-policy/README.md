# workspace-policy

Checks the rules of this workspace that Cargo, Clippy and rustfmt do not check.
The rules' data stands in `.config/rust-policy.toml`.

```sh
cargo run -p workspace-policy -- prose       # line width, long documents, links
cargo run -p workspace-policy -- wrap crates/aprs   # wrap long lines in aprs
cargo run -p workspace-policy -- check       # package list and lint tables
cargo run -p workspace-policy -- ci mmdvm    # check, then lint and test a package
```

`prose` and `wrap` take files and folders, `ci` and `features` take packages;
without any they work on the whole workspace. `--root DIRECTORY` names a
workspace other than the current directory. A command that finds something
prints it, one finding a line. The exit code is 0 after success, 1 after a
finding or another failure and 2 for a wrong command line. `lint.sh` runs
`check` and `prose`.

## `prose` and `wrap`

`prose` reads every text file that Git tracks or would add:

| Rule | Files |
| --- | --- |
| A line has at most 80 columns. | Markdown, and comments with a line of their own in Rust, without their indentation |
| A document has at most 500 lines. | Markdown |
| No em dash (U+2014). | all |
| A link to a file or a heading of the repository leads there. | Markdown |

`wrap` fills the paragraphs that have a line wider than that. It changes only
where lines end. Both leave alone what cannot be broken: tables, headings, code,
link definitions, HTML, hard line breaks, a single long word or link, and text
that somebody laid out by hand, with columns or a deeper indentation.

## `check`

- The packages and fuzz workspaces of the policy file are those of the root
  manifest and the folders.
- The workspace forbids `unsafe_code` and denies Clippy's `all`, `pedantic`,
  `nursery` and `cargo`. Every package keeps these four groups at `deny` or
  `forbid`; no exception can weaken them.
- Each difference between the lints of a package and those of the workspace, a
  missing lint included, needs one entry in the policy file. An entry without a
  difference fails.
- A manifest that restates lint tables has the comment
  `KNOWN DIVERGENCE FROM WORKSPACE`.
- A fuzz workspace restates the lint tables of the root unchanged, and its
  package inherits them.

- A package has the features that its feature sets name.

## `ci` and `features`

`ci` runs `check`, then `cargo clippy --all-targets -- -D warnings` and
`cargo test` in the folder of each package: with its default features, then with
each feature set of the policy file. It stops at the first failure. The variable
`CARGO` can name another Cargo.

`features` prints these sets, one a line, as arguments for Cargo:

```text
-p mmdvm --no-default-features --features probe
```

## The policy file

`version = 1`, then:

| Entry | Fields |
| --- | --- |
| `generated` | files and folders that a program made; `prose` and `wrap` skip them |
| `[[packages]]` | `name`, `path`, `features` |
| `[[fuzz]]` | `manifest` |
| `[[deviations]]` | `package`, `group`, `lint`, `level`, `reason` |

Paths are relative to the root, in ASCII letters, digits, `_`, `-`, `.` and `/`.
`features` lists the feature sets that are checked besides the default one, each
as Cargo takes it: `--all-features`, `--no-default-features`, `--features a,b`
or the last two together. A deviation's `level` is the lint's setting,
`<level>:<priority>` when it has a priority, or `omitted`.

GPL-2.0-or-later.
