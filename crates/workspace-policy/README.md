# workspace-policy

Checks the rules of this workspace that Cargo, Clippy and rustfmt do not check.
The rules' data stands in `.config/rust-policy.toml`.

```sh
cargo run -p workspace-policy -- prose       # line width, long documents, links
cargo run -p workspace-policy -- wrap crates/aprs   # wrap long lines in aprs
cargo run -p workspace-policy -- check       # packages, what they use, lints
cargo run -p workspace-policy -- ci mmdvm    # check, then lint and test a package
cargo run -p workspace-policy -- commits     # what a push would publish
```

`prose` and `wrap` take files and folders, `ci` and `features` take packages;
without any they work on the whole workspace. `--root DIRECTORY` names a
workspace other than the current directory. A command that finds something
prints it, one finding a line. The exit code is 0 after success, 1 after a
finding or another failure and 2 for a wrong command line. `lint.sh` runs
`check` and `prose`.

## `commits`

Run it before every push. It checks the commits that the upstream branch does
not have, or those of a range such as `origin/main..HEAD`:

- Each one has a valid signature.
- The message begins with a scope, a colon and a small letter:
  `mmdvm: read a frame`. The scope is a package, an app, or one of `scopes` in
  the policy file. The message has no em dash and no `Co-Authored-By`.
- `fixup!`, `squash!` and `amend!` commits are folded.
- A commit has at least `fewest_lines` changed lines, or it is the only one for
  its package. All `scopes` count as one package.
- Beside a commit of that size, none has fewer than `tiny_lines`: fold it into
  the commit that it belongs to.
- A commit has the scope of the package that it changes most. It can take along
  a change of another package that has fewer than `fewest_lines` and no commit
  of its own.
- No private text is in the added lines, the names of files, the message or the
  names of the people.

The private texts stand in a file outside of the repository, one a line, such as
a callsign, the name of a network or a key, each with at least four letters or
digits. `#` begins a comment. A key is also found when it is written as a list
of bytes. A finding tells the line of the list, never the text. Name the file
once:

```sh
git config policy.private ~/private-texts.txt
```

`commits` also prints the local branches with work that the current branch does
not have, so that none is forgotten. This is no finding.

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
- A package depends on exactly the packages of this workspace that its `uses`
  lists, and its tests and examples also on those of `tests_use`. So a new
  dependency between two packages is a decision that a reviewer sees.
- No package hands out the items of another one with `pub use`, so that each
  item has one path.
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
- The files and folders that `[commits]` names exist.

## `ci` and `features`

`ci` runs `check`, then `cargo clippy --all-targets -- -D warnings` and
`cargo test --no-fail-fast` in the folder of each package: with its default
features, then with each feature set of the policy file. A failure does not stop
it, and the error at the end names every command that failed. The variable
`CARGO` can name another Cargo.

With `--target` it runs only Clippy, for another system. This finds code that
does not compile there, without a linker and before a push:

```sh
rustup target add x86_64-pc-windows-gnu
cargo run -p workspace-policy -- ci --target x86_64-pc-windows-gnu tmd750-repl
```

A package that builds C code also needs a C compiler for that system.

`features` prints these sets, one a line, as arguments for Cargo:

```text
-p mmdvm --no-default-features --features probe
```

## The policy file

`version = 1`, then:

| Entry | Fields |
| --- | --- |
| `generated` | files and folders that a program made; `prose` and `wrap` skip them |
| `[commits]` | `fewest_lines`, `tiny_lines`, `scopes`, `folders`, `shared` |
| `[[packages]]` | `name`, `path`, `features`, `uses`, `tests_use` |
| `[[fuzz]]` | `manifest` |
| `[[deviations]]` | `package`, `group`, `lint`, `level`, `reason` |

Paths are relative to the root, in ASCII letters, digits, `_`, `-`, `.` and `/`.
`features` lists the feature sets that are checked besides the default one, each
as Cargo takes it: `--all-features`, `--no-default-features`, `--features a,b`
or the last two together. `uses` and `tests_use` are sorted. A deviation's
`level` is the lint's setting, `<level>:<priority>` when it has a priority, or
`omitted`. In `commits`, `folders` are the scopes with a folder that is no
package, `scopes` those that may change every file, and `shared` the files that
every scope may change.

GPL-2.0-or-later.
