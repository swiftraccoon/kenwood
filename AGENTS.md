# Kenwood radio workspace

Rust workspace for the Kenwood TH-D75 and TM-D750, a D-STAR reflector stack, a
BrandMeister REWIND DMR receive stack, packet-radio crates, and native
iPadOS/macOS apps. Per-crate rules live in each crate's `AGENTS.md` and load
only when files in that crate are touched; read a sibling crate's file
explicitly when a change crosses crates.

## Standard

- Follow [RUST_STANDARDS.md](RUST_STANDARDS.md): the adopted Rust Style Guide,
  every applicable Rust API Guideline, and the enumerated Google additions. Read
  [CONTRIBUTING.md](CONTRIBUTING.md) for the review workflow. Keep contracts in
  rustdoc and READMEs, and document scoped policy deviations with their
  rationale.
- Style rules prioritize readability and maintainability over writeability.
  Apply this principle within the safety, protocol, dependency and lint
  requirements; record scoped deviations rather than silently weakening a rule.
- These crates are the reference Rust implementation for the TH-D75 and TM-D750:
  usable without reading the source, safe by construction, and documented to the
  standard library's level. The bar is the highest level of professionalism
  found in any comparable project and nothing lower; difficulty, verbosity or
  slower delivery never justify relaxing a rule in this file.
- Linting and typing are as strict as the toolchain allows: every lint group in
  the Clippy policy stays denied, no suppression is added for convenience, and
  every boundary uses validated newtypes and enums that reject invalid values at
  construction, never raw integers or strings.
- `kenwood-thd75` and `kenwood-tmd750` carry the smallest dependency set that
  works, ideally none beyond the shared workspace crates. Every external crate
  must do something the standard library cannot and must meet the dependency
  rule under Workspace boundaries.
- Every public item has a rustdoc that states its contract; every README is the
  crate's published front page and is doc-tested wherever the toolchain allows.
- Every committed claim is checked before it lands: against the code for
  behavior, against the named firmware and interface for hardware facts, and
  against the cited upstream for protocol facts. A claim that cannot be checked
  is written as unverified, never asserted.
- Prose is plain and factual: no hype, no marketing, no superlatives, no filler.

## Process rules

- Experimental APIs prioritize correctness and clarity over compatibility: make
  breaking changes when they improve the design, migrate workspace consumers,
  and add no compatibility shims.
- Documents and comments follow the `D-*` rules of `RUST_STANDARDS.md`: 80
  columns, at most 500 lines per Markdown file, no em dash (U+2014), no link
  that leads nowhere, quick start first, one home per fact, plain short
  sentences. `workspace-policy prose`, a part of `lint.sh`, checks the first
  four; `cargo run -p workspace-policy -- wrap <path>` breaks long lines. For a
  dash choose a semicolon, a colon, commas or parentheses, or reword; never swap
  in a hyphen. En dashes and box-drawing characters are fine. The generated
  files under `generated` in `.config/rust-policy.toml` are exempt.
- Commit locally as work completes, without asking. NEVER push until the user
  says to. NEVER `git add -A`; stage explicit paths. NEVER add Co-Authored-By
  lines.
- Split staged work into several commits by unstaging the other paths
  (`git reset -q -- <paths>`) and running `git commit` without a pathspec;
  `git commit -- <paths>` commits working-tree contents and sweeps in unstaged
  edits.
- NEVER use bulk text replacement (sed, perl, awk, python one-liners, shell
  loops over files) on source or prose. Read each file and edit it individually;
  every bulk insertion in this codebase has broken a file.
- Library crates must be compiling, tested and lint-clean before their TUI or
  REPL consumers are touched.
- Run `./lint.sh` once on the completed working tree before committing. Reuse
  that result while splitting or rewriting commits when the checked files are
  unchanged; check intermediate snapshots when changed commit boundaries
  introduce new code combinations. Run `./ci-local.sh` before every push.
- Do not reflexively pipe output through `head` or `tail`; `grep` for what you
  need or redirect to a file.
- Commit messages describe behavior and policy, not the cleanup job: no line or
  test counts, no file paths, no "squash/consolidated" framing.
- Every commit subject starts with the package name (`kenwood-tmd750:`,
  `tmd750-repl:`) or `docs:`, `ci:`, `build:`, `lint:`, `README:` for shared
  configuration and documentation, followed by a lowercase description. Never
  use a `workspace:` scope for crate changes.
- Group related work into one commit per crate with 1,000 changed lines or more.
  A smaller one stands only as the single commit for its crate in a push;
  `docs:`, `ci:`, `build:`, `lint:` and `README:` count as one crate. Never
  leave a tiny commit: fold fewer than 250 lines into the commit that they
  belong to, also when it is that of another crate. `workspace-policy commits`
  checks this.
- Fold a fix into an unpushed commit with `git commit --fixup=<sha>` then
  `git rebase --autosquash origin/main`; git 2.55 needs no `-i`.
- Reword while folding with an `amend! <subject>` commit whose body is the full
  new message; to fold into a commit already on `origin`, rebase onto that
  commit's parent. Merge non-adjacent commits by rebuilding on a branch from
  `origin/main` (`git cherry-pick -n <shas>` per group,
  `git commit --date=<base author date>`), check `git diff --quiet <old> <new>`,
  then `git checkout -B main`.
- A rebase stopped by `index.lock: File exists` hit a transient lock from
  another git process; resume with `git -c core.editor=true rebase --continue`.
- Never reference gitignored or internal-only context from committed content
  (README, source comments, commit messages, PR descriptions):
  `CLAUDE.local.md`, `docs/`, `specs/`, `phases/`, `ref/`, internal ticket IDs,
  and local reverse-engineering tools or their endpoints. A gitignored directory
  that a shipped program creates as its default output (the REPL capture
  directory) may be documented as that program's output. Cite public upstreams
  de-pathed (see Reference hierarchy); the two carve-outs are listed there.
- A superseded finding must be corrected wherever it was written: the
  instruction file, the doc comment on the constant it produced, and anything
  that reasoned from it. Grep for the constant, not the prose; a corrected limit
  also changes the constant's value and its boundary test.
- TM-D750 operator state: verify CAT state directly instead of asking for menu
  or screen confirmations. Require an independent control path (the
  control-panel USB endpoint) before any Terminal activation; never a
  same-interface escape or a power cycle. Never repeat an MCP session or bypass
  the uncertain-framing safeguards to work around a silent radio; a consumed
  one-shot approval does not cover another attempt.

## Documentation and comment register

Committed doc comments, READMEs and comments state the contract: inputs, units,
deadlines, byte counts, frame sequences, error variants and their triggers,
ownership and cancellation boundaries, and hardware facts with their qualifying
firmware and interface. Say what the item is before any caveat.

- One scope statement per module or README section, never per item; delete every
  further "does not prove / does not establish" clause.
- Never document an item only by what it is not; a constant states what it
  bounds.
- Replace approval vocabulary ("separately approved", "operator approval",
  "grants retry authority") with the enforceable precondition: the flag, the
  state checked, or the error returned.
- Prefer the named mechanism over house vocabulary: "the open connection", "the
  fsynced journal record", "returns `Error::X`", not "owner", "durable intent",
  "evidence", "admission", "qualification".
- Comments state current behavior, not how it was reached: no first-person
  narrative, no superseded implementation, no fix rationale.
- Operator-facing strings carry state and next action only.
- Dated bench runs, approvals, capture paths, per-attempt timings and
  verification history belong in the gitignored qualification ledgers under
  `docs/`; a crate's `CLAUDE.local.md` keeps only the facts and gotchas they
  established, and committed prose keeps only the tested configuration tuple and
  any timing or protocol fact a caller must handle.
- Instruction files (`AGENTS.md`, `CLAUDE.local.md`) hold rules, gotchas and
  non-generic commands only: no session narrative, no dated ledgers, no
  directory trees or module maps. Those of a crate stay under 200 lines.

## Commands

```bash
./lint.sh                   # full gate: unsafe audit, clippy --all-targets, nextest + doctests, docs, fmt, audit, deny, machete
./lint.sh -q                # quiet: only failures print
./lint.sh -q -p <package>   # edit-loop scope for one package; the full gate is still required before a commit
./lint.sh --fix             # cargo fmt --all, line breaks in prose and clippy --fix first
cargo nextest run -p <package> -E 'test(<substring>)'   # one test; -E 'binary(<target>)' for one test binary
cargo test -p <package> --doc                            # doctests; nextest never runs them
cargo run -p workspace-policy -- commits    # what a push would publish: signatures, scopes, sizes, private texts, forgotten branches
```

- Pin the toolchain for every cargo invocation, including `./lint.sh`:
  `PATH="$HOME/.rustup/toolchains/1.99.1-aarch64-apple-darwin/bin:$PATH"`.
  Another installed `cargo` or Clippy earlier on PATH can bypass
  `rust-toolchain.toml`; `rustup run 1.99.1` alone does not prevent another
  Clippy executable from being selected.
- Keep `llvm-tools-preview` in the pinned toolchain's components. On Apple
  Silicon, it supplies the LLVM shared library required by directly invoked
  `rust-objcopy`; add it with
  `rustup component add llvm-tools-preview --toolchain 1.99.1`.
- Package names differ from directories for two crates: `-p kenwood-thd75` (not
  `thd75`) and `-p kenwood-tmd750` (not `tmd750`). `Cargo.lock` is gitignored;
  never stage it.
- Scoped clippy must match the gate:
  `cargo clippy -p <pkg> --all-targets -- -D warnings`. Without `-D warnings`,
  warn-level rustc lints pass locally and fail `lint.sh`.
- Never pipe `./lint.sh` before acting on its status:
  `lint.sh | tail -1 && git commit` commits on failure. Run it bare or with
  `set -o pipefail`.
- A background gate wrapper must `exit $rc` with the gate's status, and any
  commit chain must test that status, never merely print it.
- Make no edits while a background `./lint.sh` runs; its result then covers a
  mixed tree, so rerun it after the edit.
- `git grep` skips untracked files: after a plain `mv` rename, check leftovers
  with `grep -r` or the compiler.
- On failure `./lint.sh` writes `.lint-failures/<step>.log`; read that instead
  of rerunning. Old logs are never cleaned up, so only the steps marked ✗ in the
  current run are live.
- Two crates ship `examples/monitor.rs` (thd75, aprs-is) and collide in the
  shared target directory: always `cargo run -p <crate> --example monitor`,
  never `./target/debug/examples/monitor`.
- `-E 'test(<substring>)'` matches test names (module path included), never
  binary names: an integration binary whose tests lack the substring is skipped
  silently, so check the `N tests run` count or use `binary(<target>)`.
- Run `cargo fmt --all` once at the end of an edit batch: a mid-batch format
  rewrites anchors and forces every later edit to re-read its file.
- Run `cargo fmt` inside each edited standalone fuzz workspace under
  `crates/*/fuzz`. A new target also needs its `[[bin]]` in that
  `fuzz/Cargo.toml` and a row in `.github/workflows/fuzz.yml`, whose matrix
  lists every target CI runs.

## Workspace boundaries

- `uses` and `tests_use` in `.config/rust-policy.toml` list the packages of the
  workspace that each package depends on, and `workspace-policy check` compares
  them. A new dependency between two packages is a decision: check it against
  the rules below before you add it there.
- Each item has one path: no package hands out the items of another with
  `pub use`, which the same check refuses. There are no compatibility adapters.
- The two MCP live-session engines (TH-D75 and TM-D750) stay separate: framing,
  retry, entry/exit timing and recovery differ. Do not merge them.
- Keep the two CAT libraries separate. Their `Frequency` domains, field parsers
  and `ProtocolError` types differ. Both use the `CTCSS_DECIHERTZ` and
  `DCS_CODES` tables in `kenwood-schema`.
- `kenwood-tmd750` and `tmd750-repl` never depend on `kenwood-thd75`, directly
  or through another package.
- Keep the packet-radio dependency graph acyclic. `ax25-codec`, `kiss-tnc` and
  `nmea-codec` have no workspace dependencies. They and `aprs` perform no I/O
  and never read the clock.
- `aprs` and `aprs-is` each use `ax25-codec` and `nmea-codec`. Keep KISS
  framing in `kiss-tnc` and modem I/O in `kiss-link`. The Tokio client
  `aprs-is` owns the TCP connection and its clock. `aprs-station` combines
  the packet port with APRS and gateway rules.
- `dstar-gateway-core`, `mmdvm-core` and `dmr-rewind-core` are sans-io and never
  read the clock; their tokio shells `dstar-gateway`, `mmdvm` and `dmr-rewind`
  own the I/O and the clock.
- `dstar-station` combines a link of `dstar-gateway` with a modem of `mmdvm`, as
  `aprs-station` does for packets, and never depends on a radio crate.
- `unsafe_code = "forbid"` is workspace-wide. Hand-written unsafe is confined to
  `crates/kenwood-transport/src/bluetooth.rs` and
  `crates/thd75/src/screen/vision.rs`. `lodestar-core` and `azimuth-core` omit
  the Cargo lint only for generated UniFFI scaffolding. `lint.sh` audits this
  exact path list.
- New dependencies need large community support and many active maintainers.
- Tracked developer automation is Rust-only; `tools/` is untracked local
  scratch. Product sources also include the Swift/DriverKit Lodestar and Azimuth
  apps.

## Reference hierarchy

- Verified third-party sources (MMDVMHost, ircDDBGateway, dsdcc, mbelib, OP25,
  DStarRepeater, dsd-fme; public GitHub repos, cloned locally under gitignored
  `ref/`) are the reference for protocol behavior. In committed code cite them
  de-pathed: `MMDVMHost/Modem.cpp:42`, never `ref/...`.
- Non-public references (decompiled software, RE data, firmware images) are
  never cited in committed content, with two carve-outs:
  `crates/mbelib-rs/src/encode/kenwood/` (firmware provenance for opaque tables,
  extracted under DMCA §1201(f)) and the MCP menu-schema pipeline
  (`mcp-d75-extract`, the generated manifests and registries, the "decompiled
  member name" phrase in `crates/thd75/README.md`). The carve-outs cover
  provenance, not conclusions: a firmware-derived claim that proves wrong is
  corrected in the committed doc.
- Our own code is not a reference for firmware behavior; never justify a
  hypothesis with "Lodestar does X".
- Never reference D74 documentation; D74 assumptions have been wrong every time.
- The TM-D750 MCP text writer uses NUL padding; the TH-D75 space-padding
  override for `MyCallsignDvGateway` is D75-only.

## CI

- Build, lint and test platforms pin Rust 1.99.1; `rust-toolchain.toml` matches.
  Packages declare Rust 1.99 as their minimum supported compiler. Instrumented
  fuzz execution uses nightly. Symptom of unintended drift: new Clippy
  diagnostics and trybuild stderr mismatches that CI never sees.
- A new RUSTSEC advisory fails the gate: try `cargo update <crate>` first. With
  no semver-compatible fix, add paired documented ignores in both
  `.cargo/audit.toml` and `deny.toml`. A duplicate-version `skip` names a whole
  release line (`crate@0.5`, never `crate@0.5.2`), since a pinned patch goes
  stale when a fresh lockfile picks up the next release; drop entries a fresh
  lockfile reports as unmatched or unnecessary.
- CI resolves a fresh lockfile, so a green local gate proves nothing about it.
  Reproduce cargo-deny duplicates with `cargo generate-lockfile` (back up
  `Cargo.lock` first) and `cargo deny check bans`.
- The persistent `target/clippy-gate` dir and CI's rust-cache reuse clippy
  fingerprints, so a pre-existing `-D warnings` violation (e.g.
  `missing_assert_message`) stays hidden until an edit to that module or its
  dependencies invalidates the fingerprint; a green gate is not proof the whole
  tree is clippy-clean.
- Scratch source snapshots use a separate Cargo target directory; their
  path-dependency metadata must not replace the main gate cache.
- `gh run list --commit <sha>` returns nothing here; list unfiltered with
  `--json headSha` and filter. A scratch `git worktree` with CRLF-converted
  files stands in for the Windows runner.
- nextest flags tests `slow` when the first run after a source change includes
  the rebuild; rerun before diagnosing.
- The Ubuntu, Fedora, macOS and Windows jobs run `workspace-policy ci`: it lints
  and tests each package by itself, with its default features and with each
  feature set that `.config/rust-policy.toml` lists for it. `lint.sh` and
  `ci-local.sh` take their feature sets from the same list.
- Docs publishing runs on macOS so native transport API pages exist. The
  publisher keeps implicit library-over-binary target selection. A local render
  checks the generated pages. Deployment runs on pushes to main.
- KI4LAX spec comparisons in `crates/thd75/tests/spec_audit.rs` are `#[ignore]`.
  Run them with
  `THD75_KI4LAX_SPEC=/absolute/path.json cargo test -p kenwood-thd75 --test spec_audit -- --ignored`.
- `lint.sh` requires `cargo-audit`, `cargo-deny`, `cargo-machete`,
  `cargo-nextest`, `shellcheck`, `taplo` and `mdbook`. The full gate and both
  TM-D750 emulator gates build the bundled Unicorn engine unless `pkg-config`
  finds Unicorn 2 or later. The bundled build needs CMake and a native C/C++
  toolchain. Use Make or Ninja on Unix and Ninja for MSVC. AArch64 and x86-64
  GNU/Linux builds also need `libatomic`.
- Windows: D-STAR fixtures that touch directory durability go through the
  explicit durability seam, never a Unix directory open plus sync.
- `ci-local.sh` checks the unpushed commits with `workspace-policy commits` and
  runs Ubuntu and Fedora on k8s pods; its macOS step is commented out, so
  `./lint.sh` covers macOS. Its source snapshot includes the ignored
  `Cargo.lock`; the pods check that resolved graph, while GitHub CI resolves a
  fresh one. The script deletes stale pods before starting and reports kubectl
  errors. macOS `ar` warnings starting `warning: kenwood-thd75@` are harmless.
  zsh: `$pipestatus` is lowercase and unquoted variables do not word-split (use
  `xargs` or `${=var}`).
- `ci-local.sh` catches Linux-only `dead_code` the macOS `lint.sh` cannot: an
  item used only under `#[cfg(any(target_os = "macos", test))]` is dead in a
  Linux non-test build and fails `-D warnings`. Gate such helpers with the same
  `cfg`.
- A test through a `cfg!(target_os = "macos")` early return passes `lint.sh` and
  fails Linux and Windows CI: assert each platform's outcome, or gate the test
  with `#[cfg(target_os = "macos")]`.
- `ci-local.sh` takes the files that Git tracks and new ones that it does not
  ignore; stage tracked-file deletions (`git rm`) before running it, or its tar
  fails with `Cannot stat` on the removed paths.

## File naming

- `AGENTS.md` is the tracked, tool-neutral instruction file at the root and in
  each crate.
- The `CLAUDE.md` beside it holds only `@AGENTS.md`, the import Claude Code
  reads.
- `CLAUDE.local.md` is the gitignored operator file: pinned protocol facts,
  local tool setup, hardware checklist. Never reference it from committed
  content.

## Agents

- Subagents run on `opus` (Opus 5.6) with `max` effort, never Fable. At most
  about ten agents per task: one editor per disjoint file group plus one
  synthesizer or verifier, never one agent per finding.
- Never unilaterally subset a plan; execute what was written or ask.
- After subagent work run `cargo fmt --all`, then verify the claimed scope on
  disk with `git diff --stat <path>`; agent reports describe intent, not
  outcome.
- Parallel editors own disjoint file sets and share the cargo target directory:
  run the scoped gate once at the end, and wait and retry (never edit) when a
  failure lands in another editor's file.
- A workflow interrupted by a usage-limit pause keeps running; before
  relaunching, check its `journal.jsonl` for missing `result` lines and
  `find . -mmin -15` for live writers.

## Documentation gates

- The `tmd750-fw` and `tmd750-emu` libraries doctest their READMEs. The
  `tmd750-fw-cli` and `tmd750-emu-cli` binary targets parse the README
  commands in unit tests and exercise behavior in integration tests.
  Include `tmd750-emu-cli/unicorn` when publishing the workspace docs so
  the optional emulator API is visible.
- `cargo doc` resolves intra-doc links only on items it renders, so `lint.sh`
  runs `--document-private-items`.
- Removing a `use` can break an intra-doc link that resolved through it; clippy
  still passes. Link by full path instead.
- Implicit `cargo doc` selection prefers a library over its same-name binary
  (`thd75-repl` is the trap); the full gate selects `--lib --bins`. Do not add
  `--lib` to a bin-only package such as `sextant`.
- Every README included through `#![doc = include_str!]` is a published API
  front page. Put identifiers in backticks (`clippy::doc_markdown`), use
  absolute GitHub URLs for repository links and mark Rust examples that open
  ports with `rust,no_run`. `cargo test --doc` skips binary crates, prose and
  fences marked `text` or `ignore`.
- The only mdBook is `crates/dstar-gateway/book`. Its `book.toml` sets
  `create-missing = false`. mdbook does not check links;
  `workspace-policy prose` does.
- A new Markdown file needs an exception in `.gitignore`, which ignores `*.md`.
- Generated registries (`crates/thd75/src/memory/menu_fields.rs`,
  `crates/tmd750/src/memory/menu_fields.rs`) and manifests are never
  hand-edited. Change the generator templates in
  `crates/mcp-d75-extract/src/rustgen.rs`, regenerate, and keep the untouched
  artifacts SHA-identical.

## Rust knowledge hygiene

- Never claim a feature is nightly-only or unstable without verifying; when
  unsure what the stdlib can do, write a ten-line test and run it.
- Local docs: install the pinned documentation with
  `rustup component add rust-docs --toolchain 1.99.1`, then open it with
  `rustup doc --toolchain 1.99.1 --std`. Online stable documentation may
  describe a newer compiler than the pinned gate.
- Same discipline for platform APIs: read the primary Apple doc page before
  asserting that something is impossible on iOS or macOS.
- `#![expect(lint)]` is stable since 1.81; use it instead of `#![allow(lint)]`
  so a stale suppression fails.
- `fancy_regex` patterns must not open with `(?m)^\s*`; over long whitespace
  runs `\s*` backtracks until the limit trips. Anchor with `^[ \t]*`; the
  `regex` crate is unaffected.
- clap `ValueEnum` renders `PmName1` as `pm-name1` (no hyphen before a trailing
  digit); a variant that must match a library key such as `pm-name-1` needs
  `#[value(name = "...")]`.

## Clippy policy

- `clippy::all`, `pedantic`, `nursery` and `cargo` are denied in every crate,
  plus `missing_docs`, `elided_lifetimes_in_paths`, `trivial_casts` and
  `unused_qualifications`; clippy runs with `--all-targets`.
- Never add `#![allow(...)]` without explicit approval; `allow_attributes` is
  denied, so use `#[expect(<lint>, reason = "...")]`. If clippy reports the
  expectation unfulfilled, the suppression was unnecessary.
- `clippy::doc_markdown` flags CamelCase proper nouns such as EchoLink: backtick
  them in rustdoc (no `doc-valid-idents` config exists); in clap help text name
  the CLI value instead.
- Fix the code instead of suppressing: `buf.get(..n).expect("n within buf")` not
  `&buf[..n]`; `unreachable!` not `panic!`; `assert!(expr.is_err())` not
  `expect_err`; `HashSet<Enum>` instead of `struct_excessive_bools`.
- `#[cfg_attr(test, expect(...))]` is banned: it checks the build predicate, not
  that the item is a test.
- `dead_code` expectations cannot stage a new module: a module-level expect
  makes everything live, and an item-level expect on a test-only caller is
  unfulfilled in the test build. Wire a real consumer instead.
- `#[expect]` is evaluated per target, not per cfg block; split
  `#[cfg(target_os)]` branches into separate functions. Local `./lint.sh` covers
  macOS; the portable GitHub gate and `./ci-local.sh` cover Linux.
- `drop(map.insert(..))` on a `Copy` value is `dropping_copy_types`; bind it as
  `let _previous = ...`.
- An `#[expect(deprecated)]` for a dependency's deprecation needs that release
  as the dependency's minimum version (`tokio = "1.54"`); an older lockfile
  otherwise fails it as unfulfilled.

## Cargo `[lints]` inheritance

- A crate-level `[lints.<group>]` block replaces the workspace block entirely;
  `workspace = true` cannot be mixed with per-lint overrides. Override crates
  (`kenwood-transport`, `thd75`, `thd75-tui`, `thd75-repl`, `lodestar-core`,
  `azimuth-core`) restate every workspace lint except documented generated-code
  exceptions and carry a "KNOWN DIVERGENCE FROM WORKSPACE" comment; add no new
  override without one.
- `unsafe_code = "forbid"` cannot be weakened at crate level from source; crates
  that need unsafe or generated FFI override `[lints.rust]` in Cargo.toml and
  still deny unsafe outside the audited files.
- `unused_crate_dependencies` fires per compilation unit: fix with
  `use <dep> as _;` in `src/main.rs`, every `tests/*.rs`, and `#[cfg(test)]` in
  `lib.rs` for dev-dependencies; never with a blanket allow.

## Test code

- Tests return `Result<(), Box<dyn std::error::Error>>` and use `?`;
  `.unwrap()`, `.expect()` and `panic!` are not used. `Option::expect` becomes
  `.ok_or("...")?`; `expect_err` becomes
  `assert!(matches!(result, Err(Variant)), "{result:?}")`.
- Fixtures use infallible constructors:
  `Callsign::from_wire_bytes(*b"W1AW    ")`, `Module::C`,
  `SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30001)`,
  `StreamId::new(0x1234).unwrap()` in a `const fn` (const `Option::unwrap`
  panics at compile time).
- `type TestResult = std::result::Result<...>` only in crates whose
  `use super::*` imports a one-parameter `Result` alias; elsewhere the
  qualification trips `unused_qualifications`.
- Proptest: `fn to_test_err<E: Debug>(e: E) -> TestCaseError` with
  `.map_err(to_test_err)?`, and `.prop_filter_map("reason", |x| T::new(x).ok())`
  for validated types.
- When tests and implementation land together, prove the critical tests can
  fail: mutate the load-bearing behavior, watch the exact tests go red, restore
  byte-identically, rerun green.
- Const: `Option::unwrap` is const since 1.83; `Result::unwrap` is not (match
  with `unreachable!`). `const fn` cannot deref a `Vec` or call `try_from`; make
  such functions non-const rather than `as`-narrowing.
- A test whose only `?` is removed trips `unnecessary_wraps`; keep one real
  fallible step and bind its value (`let _baseline = parse(&arguments())?;`) so
  `unused_results` stays satisfied.
- `MockTransport` never fails on unconsumed expectations: end tests that own the
  mock with `assert_complete()`; where a host consumes it, assert a value only
  the script's last replies produce.
- Script a held reply with `expect_reads(command, &[])` then
  `queue_read_delayed(reply, delay)` with a `Duration`; the delay is real time,
  so keep it just past the deadline under test.
