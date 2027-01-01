# Contributing

Rust libraries and programs are in [`crates/`](crates/), the native apps in
[`apps/`](apps/). The rules are in [RUST_STANDARDS.md](RUST_STANDARDS.md), in
the root `AGENTS.md` and in the `AGENTS.md` of each crate that you change.

## Quick start

1. Install [Rust](https://rustup.rs). `rust-toolchain.toml` selects 1.99.1 with
   Clippy, rustfmt and `llvm-tools-preview`, whose LLVM library `rust-objcopy`
   needs on Apple Silicon.
2. Install the other tools of the gate: `cargo-nextest`, `cargo-audit`,
   `cargo-deny`, `cargo-machete`, `taplo`, `mdbook`, `shellcheck`, CMake, and
   Make or Ninja; on a Mac also Xcode and XcodeGen. `./lint.sh` names a missing
   tool and how to install it.
3. Put the pinned toolchain first, so that no other Clippy runs:

   ```sh
   export PATH="$(rustup run 1.99.1 rustc --print sysroot)/bin:$PATH"
   ```

4. Check one crate while you edit, and everything before you commit:

   ```sh
   ./lint.sh -q -p ax25-codec
   ./lint.sh
   ```

| Command | Use |
| --- | --- |
| `./lint.sh --fix` | Format, break long lines of prose and apply Clippy's fixes first |
| `cargo run -p workspace-policy -- wrap crates/aprs` | Break long lines of prose in one folder |
| `cargo run -p workspace-policy -- commits` | [Check the commits](crates/workspace-policy/README.md#commits) that a push would publish |
| `./ci-local.sh` | The same, then the Ubuntu and Fedora checks in Kubernetes pods, before every push |

A failed step leaves its output in `.lint-failures/`; read it before you run the
gate again. Change no file while the gate runs.

The gate builds `tmd750-emu` and `tmd750-emu-cli` with and without `unicorn`. An
installed Unicorn 2 or later is used if `pkg-config` finds it. Otherwise CMake
and a C/C++ compiler build the bundled engine: with Make or Ninja on Unix, with
Ninja for MSVC, and with GCC's `libatomic` on GNU/Linux.

## From idea to commit

1. Find the affected public API and its callers, features and platforms.
2. Keep formatting apart from behavior. Change a generated file through its
   generator.
3. Finish a library (built, tested, linted) before the programs that use it.
   Break an API where that makes it better, change every caller and keep no old
   form. List a new package in `Cargo.toml` and in `.config/rust-policy.toml`.
4. Write the contract and an example with the code. Examples run as doctests;
   `no_run` is for those that need a radio or a network.
5. Test the new behavior. Break the code on purpose, see the test fail, and put
   the code back.
6. Format once at the end, also in a `fuzz` workspace that you changed. Run the
   whole gate, then split the work into commits.
7. Stage files by name and sign each commit. A subject starts with the package
   name or with `docs:`, `ci:`, `build:`, `lint:` or `README:`. A commit changes
   1,000 lines or more, or it is the only one for its package in a push. Fold
   fewer than 250 lines into the commit that they belong to.

A passed gate stays valid while the files stay the same, whatever happens to the
commits. Check a commit on its own if it combines code that never stood
together.

## Review

Read the change as a caller would, in the rendered documentation. A review of a
whole crate uses the complete checklist of the
[API guidelines](https://rust-lang.github.io/api-guidelines/checklist.html).

- Do types and constructors keep every invariant, also through conversion,
  deserialization and mutation?
- Do names, ownership, traits and conversions follow Rust and the subject?
- Does the documentation state inputs, units, bounds, errors and effects? For
  I/O also partial progress, cancellation, deadlines and cleanup?
- Can a caller use the API without its source? Do examples show real tasks?
- Is each abstraction, clone, shared owner and formatting exclusion justified?
- Do the checks cover the crate alone, its features and its platforms?
- Is each exception to a rule limited, explained and given a condition for
  another look?

Settle findings in the same change. A lasting exception goes into
`RUST_STANDARDS.md` with its scope, reason and condition.

## Protection of `main`

[`rust-standards.json`](.github/rulesets/rust-standards.json) requires the
portable gate, the three isolated platform jobs and an up-to-date branch. The
file changes nothing by itself; an administrator adds it once:

```sh
gh api --method POST repos/{owner}/{repo}/rulesets \
  --input .github/rulesets/rust-standards.json
gh api repos/{owner}/{repo}/rules/branches/main   # the rules in force
```

The names of the checks must be those that GitHub Actions reports. A pull
request with a failed check shows whether merging is blocked.
