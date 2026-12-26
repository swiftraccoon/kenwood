#!/usr/bin/env bash
# The checks before a commit. `--help` lists them and the options. Cargo gets the
# whole workspace, so a new member needs no change here.
set -euo pipefail

cd "$(dirname "$0")"

# ---------- args ----------
QUIET=0
FIX=0
PKG=""
while [ $# -gt 0 ]; do
    case "$1" in
        -q|--quiet) QUIET=1 ;;
        --fix)      FIX=1 ;;
        -p|--package)
            if [ $# -lt 2 ]; then
                echo "Missing crate name after $1" >&2
                echo "Try '$(basename "$0") --help'" >&2
                exit 2
            fi
            PKG="$2"
            shift
            ;;
        -h|--help)
            cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Checks the whole workspace: format, Clippy, tests, documentation, unsafe code,
dependencies, shell scripts and TOML files. On macOS it also builds and tests
Azimuth and Lodestar. Each package is checked with its default features, with all
of them, and with every feature set that .config/rust-policy.toml lists for it.

Options:
  -p, --package CRATE  Check one package, for example kenwood-thd75, while you
                       work on it. The short checks still cover the workspace,
                       but packages that use CRATE are left out: check
                       everything before a commit.
  -q, --quiet          Print one line for each step, and the output of a failed
                       step.
      --fix            First format the code and apply what Clippy can fix, then
                       check.
  -h, --help           Print this help.

Variables:
  LINT_JOBS            Compile jobs at a time (default: one for each processor).
  LINT_DOCTEST_JOBS    Parts of the doctests that run side by side, 1 to 8
                       (default: 4, at most LINT_JOBS). Each part has a build
                       folder in target/doctest-gate/.
  LINT_XCODE_JOBS      Jobs of each of the two Xcode builds (default: 2).

The output of a failed step is saved in .lint-failures/STEP.log.
Exit codes: 0 every step passed, 1 a step failed, 2 wrong options.
EOF
            exit 0
            ;;
        *)
            echo "Unknown argument: $1" >&2
            echo "Try '$(basename "$0") --help'" >&2
            exit 2
            ;;
    esac
    shift
done

if [ -n "$PKG" ]; then
    SCOPE=(-p "$PKG")
else
    SCOPE=(--workspace)
fi

HOST_KERNEL=$(uname -s 2>/dev/null || true)

# The folder of all temporary files. It goes at the end, also after Ctrl-C.
TMP_DIR=$(mktemp -d)
trap 'rm -rf "$TMP_DIR"' EXIT
trap 'exit 130' INT TERM

# ---------- compile jobs ----------
detect_cpu_count() {
    local count=""
    if command -v getconf >/dev/null 2>&1; then
        count=$(getconf _NPROCESSORS_ONLN 2>/dev/null || true)
    fi
    if ! [[ "$count" =~ ^[1-9][0-9]*$ ]] && \
        command -v nproc >/dev/null 2>&1; then
        count=$(nproc 2>/dev/null || true)
    fi
    if ! [[ "$count" =~ ^[1-9][0-9]*$ ]]; then
        count=4
    fi
    printf '%s\n' "$count"
}

# End the script, because a variable has a wrong value.
wrong_value() {
    echo "$1 must be $2, not '$3'" >&2
    exit 2
}

TOTAL_JOBS=${LINT_JOBS:-$(detect_cpu_count)}
XCODE_JOBS=${LINT_XCODE_JOBS:-2}
DOCTEST_SHARDS=${LINT_DOCTEST_JOBS:-4}
[[ "$TOTAL_JOBS" =~ ^[1-9][0-9]*$ ]] || wrong_value LINT_JOBS "1 or more" "$TOTAL_JOBS"
[[ "$XCODE_JOBS" =~ ^[1-9][0-9]*$ ]] || wrong_value LINT_XCODE_JOBS "1 or more" "$XCODE_JOBS"
[[ "$DOCTEST_SHARDS" =~ ^[1-8]$ ]] || wrong_value LINT_DOCTEST_JOBS "1 to 8" "$DOCTEST_SHARDS"

# Two Cargo processes do not know of each other's compile jobs, so LINT_JOBS is
# divided: first between Clippy, which gets two thirds, and the tests, then
# between the two builds of the pages. A computer with fewer than four jobs builds
# the pages one after the other. A fuzz workspace has two jobs, and an Xcode build
# LINT_XCODE_JOBS.
if [ "$TOTAL_JOBS" -ge 4 ]; then
    PARALLEL_DOCS=1
    DOC_JOBS=$((TOTAL_JOBS / 2))
    MAIN_JOBS=$((TOTAL_JOBS * 2 / 3))
    TEST_BUILD_JOBS=$((TOTAL_JOBS - MAIN_JOBS))
else
    PARALLEL_DOCS=0
    DOC_JOBS=$TOTAL_JOBS
    MAIN_JOBS=$TOTAL_JOBS
    TEST_BUILD_JOBS=1
fi

# ---------- what to check ----------
# The fuzz targets of a crate are a Cargo workspace of their own. They are checked
# with everything and with their crate. The list can be empty, which Bash before
# 4.4 reports as unset: hence the `+` in the loops over it and over others.
FUZZ_MANIFESTS=()
for manifest in crates/*/fuzz/Cargo.toml; do
    if [ -z "$PKG" ] || grep -qxF "name = \"$PKG\"" "${manifest%/fuzz/*}/Cargo.toml"; then
        FUZZ_MANIFESTS+=("$manifest")
    fi
done

# The feature sets that a package is checked with besides its default features,
# one entry of Cargo arguments for each set. The platform jobs use the same list.
# All features together do not replace it: packages of one workspace switch
# features of their dependencies on for each other, and with all its features
# dstar-gateway has tests that link to live reflectors.
FEATURE_SETS=()
feature_list=$(cargo run --quiet -p workspace-policy -- features ${PKG:+"$PKG"})
while IFS= read -r features; do
    if [ -n "$features" ]; then
        FEATURE_SETS+=("$features")
    fi
done <<<"$feature_list"

# Only Xcode builds the two apps. Each is checked with everything and with the
# crate of its core.
AZIMUTH_APP_GATE=0
LODESTAR_APP_GATE=0
if [ "$HOST_KERNEL" = "Darwin" ]; then
    if [ -z "$PKG" ] || [ "$PKG" = "azimuth-core" ]; then
        AZIMUTH_APP_GATE=1
    fi
    if [ -z "$PKG" ] || [ "$PKG" = "lodestar-core" ]; then
        LODESTAR_APP_GATE=1
    fi
fi

# The book belongs to dstar-gateway.
BOOK_BUILD=1
if [ -n "$PKG" ] && [ "$PKG" != "dstar-gateway" ]; then
    BOOK_BUILD=0
fi

# ---------- failure log preservation ----------
FAIL_DIR=.lint-failures

# The file name of a step: every character outside [A-Za-z0-9._-] becomes `_`. A
# second run writes over the file of the first.
sanitise() {
    printf '%s' "$1" | sed 's/[^a-zA-Z0-9._-]/_/g'
}

save_failure_log() {
    local desc="$1"
    local src="$2"
    local name
    name=$(sanitise "$desc")
    mkdir -p "$FAIL_DIR"
    mv "$src" "$FAIL_DIR/${name}.log"
    printf '  (output saved to %s/%s.log)\n' "$FAIL_DIR" "$name"
}

# ---------- step runners ----------
failed=0

# Run a command or a function as one step: `run_named NAME COMMAND [ARGUMENT...]`.
# The output is always captured: a failed step shows it and saves it in
# `.lint-failures/`. Without `--quiet` it also appears at once. Cargo then writes
# to a pipe and leaves out colors; `CARGO_TERM_COLOR=always` brings them back, in
# the saved files too.
run_named() {
    local desc="$1"
    shift
    local start=$SECONDS
    local tmp
    tmp=$(mktemp "$TMP_DIR/step.XXXXXX")
    local ok
    if [ "$QUIET" -eq 1 ]; then
        if "$@" >"$tmp" 2>&1; then ok=1; else ok=0; fi
    else
        echo "── $desc ──"
        # With `pipefail` the pipeline has the exit code of the command, not of
        # `tee`.
        if "$@" 2>&1 | tee "$tmp"; then ok=1; else ok=0; fi
    fi
    local elapsed=$((SECONDS - start))
    if [ "$ok" -eq 1 ]; then
        if [ "$QUIET" -eq 1 ]; then
            printf '✓ %s  (%ds)\n' "$desc" "$elapsed"
        fi
        rm -f "$tmp"
    else
        printf '✗ %s  (%ds)\n' "$desc" "$elapsed"
        if [ "$QUIET" -eq 1 ]; then
            cat "$tmp"
        fi
        save_failure_log "$desc" "$tmp"
        failed=1
    fi
}

# The same for a command whose own text is its name.
run() {
    run_named "$*" "$@"
}

# ---------- optional auto-fix pass ----------
# It comes before the checks, so that they see the repaired tree. A failure here
# is a failed step. `--allow-dirty` lets Clippy change files that are not
# committed: read the diff afterwards.
#
# Clippy has a build folder of its own. In the one of the tests it would make
# Cargo link every test program again, and macOS check each of them again.
CLIPPY_TARGET_DIR=target/clippy-gate
TEST_TARGET_DIR=target/test-gate
CLIPPY_ENV=(env CARGO_PROFILE_DEV_DEBUG=0)
TEST_ENV=(env CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
    CARGO_BUILD_JOBS="$TEST_BUILD_JOBS")
if [ "$FIX" -eq 1 ]; then
    run cargo fmt --all
    run cargo clippy --fix --allow-dirty "${SCOPE[@]}" --all-targets \
        --target-dir "$CLIPPY_TARGET_DIR"
    run cargo clippy --fix --allow-dirty "${SCOPE[@]}" --all-targets --all-features \
        --target-dir "$CLIPPY_TARGET_DIR"
    for features in ${FEATURE_SETS[@]+"${FEATURE_SETS[@]}"}; do
        read -r -a words <<<"$features"
        run cargo clippy --fix --allow-dirty "${words[@]}" --all-targets \
            --target-dir "$CLIPPY_TARGET_DIR"
    done
    for manifest in ${FUZZ_MANIFESTS[@]+"${FUZZ_MANIFESTS[@]}"}; do
        run cargo fmt --manifest-path "$manifest" --all
        run cargo clippy --fix --allow-dirty \
            --manifest-path "$manifest" --all-targets
    done
fi

# ---------- unsafe audit ----------

# The lints of the workspace forbid unsafe code. Two files are excepted: the
# Bluetooth connection of kenwood-transport and the text recognition of
# kenwood-thd75, both for macOS. azimuth-core and lodestar-core cannot forbid it
# for the whole crate, because the code that UniFFI generates needs it, and Cargo
# does not compile `crates/thd75/probes/`. This check reads the sources of these three,
# and finds an exception from the lint in any crate.
check_unsafe_audit() {
    local allowlist='^(\./)?crates/(kenwood-transport/src/bluetooth\.rs|thd75/src/screen/vision\.rs):[0-9]+:'
    local suppressions keyword
    suppressions=$(grep -rnE \
        '(allow|expect)[[:space:]]*\([[:space:]]*unsafe_code|^[[:space:]]*unsafe_code[[:space:]]*,?[[:space:]]*$' \
        crates/*/src/ crates/*/probes/ crates/*/examples/ crates/*/tests/ \
        crates/*/fuzz/fuzz_targets/ crates/*/build.rs \
        --include='*.rs' \
        2>/dev/null | \
        grep -vE "$allowlist" || true)
    keyword=$(grep -rnE \
        'unsafe[[:space:]]*(extern|fn|trait|impl|\{)|#\[[[:space:]]*unsafe[[:space:]]*\(' \
        crates/azimuth-core/src/ crates/lodestar-core/src/ crates/thd75/probes/ \
        --include='*.rs' \
        2>/dev/null | grep -vE '^[^:]+:[0-9]+:[[:space:]]*(//|\*)' || true)
    if [ -n "$suppressions" ] || [ -n "$keyword" ]; then
        echo "ERROR: unsafe syntax or unsafe_code suppression outside the allowlist:"
        if [ -n "$suppressions" ]; then echo "$suppressions"; fi
        if [ -n "$keyword" ]; then echo "$keyword"; fi
        return 1
    fi
    return 0
}

run_named "unsafe audit (workspace-wide)" check_unsafe_audit

# ---------- em-dash ban ----------
# House style: no em dashes (U+2014) in committed prose, meaning doc
# comments, code comments, READMEs, markdown, shell/TOML/YAML comments,
# and user-facing string literals. Punctuation is chosen per sentence
# (semicolon between independent clauses, colon before elaboration,
# comma pair or parentheses for an aside, or a reword), so a mechanical
# hyphen swap is never the fix. En dash ranges and box-drawing
# separators are unaffected: only U+2014 is banned.
#
# The pattern is assembled from its UTF-8 bytes rather than written
# literally, so this file does not trip its own check.
#
# Check tracked files and new, non-ignored files so new crates pass the
# same gate before they are staged. Ignored local scratch stays excluded.
# This gate requires a Git checkout to apply those exclusions reliably.
#
# Exempt, because their bytes are a contract rather than prose:
#   crates/thd75/data/mcp_d75_menu_schema.json    generated TH-D75 menu manifest
#   crates/tmd750/data/mcp_d750_menu_schema.json  generated TM-D750 menu manifest
#   crates/thd75/src/memory/menu_fields.rs        generated TH-D75 field registry
#   crates/tmd750/src/memory/menu_fields.rs       generated TM-D750 field registry
#   crates/mcp-d75-extract/tests/fixtures/        pinned decompilation fixtures
check_em_dashes() {
    local exempt='^crates/(thd75/data/mcp_d75_menu_schema\.json$|tmd750/data/mcp_d750_menu_schema\.json$|(thd75|tmd750)/src/memory/menu_fields\.rs$|mcp-d75-extract/tests/fixtures/)'
    local em file file_list hits grep_status
    local files=()
    if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        echo "ERROR: prose checks require a Git checkout to exclude ignored scratch."
        return 1
    fi
    em=$(printf '\342\200\224')
    file_list=$(mktemp "$TMP_DIR/files.XXXXXX") || return 1
    # Capture first so a failed Git enumeration cannot look like an empty list.
    if ! git ls-files --cached --others --exclude-standard -z >"$file_list"; then
        echo "ERROR: unable to enumerate project files for prose checks."
        rm -f "$file_list"
        return 1
    fi
    while IFS= read -r -d '' file; do
        if [ -f "$file" ] && [[ ! "$file" =~ $exempt ]]; then
            files+=("$file")
        fi
    done <"$file_list"
    rm -f "$file_list" || return 1
    [ ${#files[@]} -gt 0 ] || return 0
    grep_status=0
    hits=$(grep -HnIF -- "$em" "${files[@]}") || grep_status=$?
    [ "$grep_status" -le 1 ] || return 1
    if [ -n "$hits" ]; then
        echo "ERROR: em dash (U+2014) in project prose."
        echo "Use a semicolon between independent clauses, a colon before an"
        echo "elaboration, commas or parentheses for an aside, or reword."
        echo "$hits"
        return 1
    fi
    return 0
}

run_named "em-dash ban (tracked and new project files)" check_em_dashes

# ---------- required external tools ----------
# Without one of the tools the step fails: a check that is left out in silence
# is worse than none.
check_required_tools() {
    local missing=()
    local tool
    for tool in cargo-audit cargo-deny cargo-machete cargo-nextest shellcheck taplo mdbook; do
        if ! command -v "$tool" &>/dev/null; then
            missing+=("$tool")
        fi
    done
    # Cargo builds the emulator Unicorn, unless pkg-config finds it.
    case "$PKG" in
        ""|tmd750-emu|tmd750-emu-cli)
            if ! pkg-config --atleast-version=2 unicorn &>/dev/null; then
                if ! command -v "${CMAKE:-cmake}" &>/dev/null; then
                    missing+=("cmake")
                fi
                if [ -z "${CMAKE_GENERATOR:-}" ] && ! command -v make &>/dev/null &&
                    ! command -v ninja &>/dev/null; then
                    missing+=("make or ninja")
                fi
            fi
            ;;
    esac
    if [ "$AZIMUTH_APP_GATE" -eq 1 ] || [ "$LODESTAR_APP_GATE" -eq 1 ]; then
        for tool in xcodebuild xcodegen; do
            if ! command -v "$tool" &>/dev/null; then
                missing+=("$tool")
            fi
        done
    fi
    if [ ${#missing[@]} -gt 0 ]; then
        echo "ERROR: required lint-gate tools are missing: ${missing[*]}"
        echo "Install with:"
        for tool in "${missing[@]}"; do
            case "$tool" in
                cmake)         echo "  brew install cmake       # or: apt install cmake" ;;
                "make or ninja") echo "  brew install ninja       # or: apt install ninja-build" ;;
                shellcheck)    echo "  brew install shellcheck   # or: apt install shellcheck" ;;
                taplo)         echo "  cargo install taplo-cli --locked" ;;
                mdbook)        echo "  cargo install mdbook --locked" ;;
                cargo-nextest) echo "  cargo install cargo-nextest --locked" ;;
                xcodegen)      echo "  brew install xcodegen" ;;
                xcodebuild)    echo "  Install Xcode and select it with xcode-select" ;;
                *)             echo "  cargo install $tool" ;;
            esac
        done
        return 1
    fi
    return 0
}

run_named "required tools present" check_required_tools

# The audits read Cargo.lock, which is not in the repository. Each missing one is
# made here and each old one brought up to date, before jobs run side by side:
# otherwise Cargo could change it while an audit reads it.
ensure_lockfiles() {
    local manifest
    if [ ! -f Cargo.lock ]; then
        cargo generate-lockfile
    fi
    for manifest in ${FUZZ_MANIFESTS[@]+"${FUZZ_MANIFESTS[@]}"}; do
        if [ ! -f "$(dirname "$manifest")/Cargo.lock" ]; then
            cargo generate-lockfile --manifest-path "$manifest"
        fi
    done

    cargo metadata --format-version 1 --no-deps --all-features >/dev/null
    for manifest in ${FUZZ_MANIFESTS[@]+"${FUZZ_MANIFESTS[@]}"}; do
        cargo metadata --manifest-path "$manifest" \
            --format-version 1 --no-deps >/dev/null
    done
}

run_named "Cargo lockfiles present" ensure_lockfiles

run cargo run --quiet -p workspace-policy -- check

# ---------- parallel job groups ----------
# Checks that do not wait for each other run side by side, each as a job of one
# group:
#
#   static   format, audit, deny, machete, shellcheck, taplo, mdbook, fuzz
#   docs     the pages with the default features and with all features
#   test     the tests of the workspace
#   doctest  the parts of the doctests, each with a build folder of its own
#   native   the builds and tests of Azimuth and Lodestar on macOS
#
# A job writes its result to files that its number names (.desc, .log, .status,
# .time). `join_group` waits for a group and prints them, so the output of two
# jobs never mixes.
BG_DIR=$TMP_DIR/jobs
mkdir "$BG_DIR"
BG_NEXT_ID=0
# "GROUP NUMBER PROCESS" of each job that nobody has waited for.
BG_JOBS=()

stop_bg_pids() {
    local pid attempt alive

    # Each job has a process group of its own. A signal to the group also ends
    # the compilers and tests that the job has started.
    for pid in "$@"; do
        kill -TERM -- "-$pid" 2>/dev/null || true
    done

    # They have two seconds to end by themselves.
    attempt=0
    while [ "$attempt" -lt 20 ]; do
        alive=0
        for pid in "$@"; do
            if kill -0 -- "-$pid" 2>/dev/null; then
                alive=1
                break
            fi
        done
        if [ "$alive" -eq 0 ]; then
            break
        fi
        sleep 0.1
        attempt=$((attempt + 1))
    done

    for pid in "$@"; do
        if kill -0 -- "-$pid" 2>/dev/null; then
            kill -KILL -- "-$pid" 2>/dev/null || true
        fi
        wait "$pid" 2>/dev/null || true
    done
}

cleanup_bg() {
    local job
    local pids=()
    for job in ${BG_JOBS[@]+"${BG_JOBS[@]}"}; do
        pids+=("${job##* }")
    done
    if [ ${#pids[@]} -gt 0 ]; then
        stop_bg_pids "${pids[@]}"
    fi
    rm -rf "$TMP_DIR"
}
trap cleanup_bg EXIT

bg_step() {
    local idx="$1"
    shift
    local start=$SECONDS
    if "$@" >"$BG_DIR/$idx.log" 2>&1; then
        printf 'ok' >"$BG_DIR/$idx.status"
    else
        printf 'fail' >"$BG_DIR/$idx.status"
    fi
    printf '%s' "$((SECONDS - start))" >"$BG_DIR/$idx.time"
}

# Start a job: `start_bg GROUP NAME COMMAND [ARGUMENT...]`.
start_bg() {
    local group="$1"
    local desc="$2"
    shift 2
    local pid
    BG_NEXT_ID=$((BG_NEXT_ID + 1))
    printf '%s' "$desc" >"$BG_DIR/$BG_NEXT_ID.desc"

    # In monitor mode Bash gives a job a process group of its own, also in a
    # script. The steps in the foreground keep the group of the script.
    set -m
    bg_step "$BG_NEXT_ID" "$@" &
    pid=$!
    set +m
    BG_JOBS+=("$group $BG_NEXT_ID $pid")
}

# Print the result of the job with this number.
report_bg() {
    local idx="$1"
    local desc status elapsed
    desc=$(cat "$BG_DIR/$idx.desc")
    status=$(cat "$BG_DIR/$idx.status" 2>/dev/null || echo fail)
    elapsed=$(cat "$BG_DIR/$idx.time" 2>/dev/null || echo '?')
    if [ "$status" = ok ]; then
        printf '✓ %s  (%ss)\n' "$desc" "$elapsed"
    else
        printf '✗ %s  (%ss)\n' "$desc" "$elapsed"
        cat "$BG_DIR/$idx.log"
        save_failure_log "$desc" "$BG_DIR/$idx.log"
        failed=1
    fi
}

# Wait for all jobs of a group, then print their results in the order in which
# they were started.
join_group() {
    local group="$1"
    local job name idx pid
    local ids=()
    local others=()
    for job in ${BG_JOBS[@]+"${BG_JOBS[@]}"}; do
        read -r name idx pid <<<"$job"
        if [ "$name" = "$group" ]; then
            wait "$pid" || true
            ids+=("$idx")
        else
            others+=("$job")
        fi
    done
    BG_JOBS=(${others[@]+"${others[@]}"})
    for idx in ${ids[@]+"${ids[@]}"}; do
        report_bg "$idx"
    done
}

start_bg static "cargo fmt --all -- --check" cargo fmt --all -- --check
for manifest in ${FUZZ_MANIFESTS[@]+"${FUZZ_MANIFESTS[@]}"}; do
    start_bg static \
        "cargo fmt fuzz workspace $(dirname "$manifest")" \
        cargo fmt --manifest-path "$manifest" --all -- --check
    start_bg static \
        "cargo clippy fuzz workspace $(dirname "$manifest")" \
        env CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=2 \
        cargo clippy --manifest-path "$manifest" \
        --all-targets -- -D warnings -D unsafe-code
done

# One copy of the advisories serves all lock files. Several cargo-audit at a time
# would all change ~/.cargo/advisory-db.
check_cargo_audits() {
    local advisory_db="$BG_DIR/advisory-db"
    local manifest

    cargo audit --db "$advisory_db" --file Cargo.lock || return 1
    for manifest in ${FUZZ_MANIFESTS[@]+"${FUZZ_MANIFESTS[@]}"}; do
        cargo audit --db "$advisory_db" --no-fetch \
            --file "$(dirname "$manifest")/Cargo.lock" || return 1
    done
}

start_bg static "cargo audit resolved lockfiles" check_cargo_audits
start_bg static "cargo deny check" cargo deny check
for manifest in ${FUZZ_MANIFESTS[@]+"${FUZZ_MANIFESTS[@]}"}; do
    start_bg static \
        "cargo deny fuzz workspace $(dirname "$manifest")" \
        cargo deny --manifest-path "$manifest" check
done

# The build folders hold manifests that trybuild has made.
start_bg static "cargo machete --skip-target-dir ." cargo machete --skip-target-dir .

check_shell_scripts() {
    git ls-files -z '*.sh' | xargs -0 shellcheck
}

check_toml_format() {
    local file file_list
    local files=()
    if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        echo "ERROR: TOML checks require a Git checkout to exclude ignored scratch."
        return 1
    fi
    file_list=$(mktemp "$TMP_DIR/files.XXXXXX") || return 1
    if ! git ls-files --cached --others --exclude-standard -z -- '*.toml' >"$file_list"; then
        echo "ERROR: unable to enumerate project files for TOML checks."
        rm -f "$file_list"
        return 1
    fi
    while IFS= read -r -d '' file; do
        if [ -f "$file" ]; then
            files+=("$file")
        fi
    done <"$file_list"
    rm -f "$file_list" || return 1
    [ ${#files[@]} -gt 0 ] || return 0
    printf '%s\0' "${files[@]}" | xargs -0 taplo fmt --check
}

start_bg static "shellcheck all tracked shell scripts" check_shell_scripts
start_bg static "taplo fmt --check tracked and new project TOML" check_toml_format

if [ "$BOOK_BUILD" -eq 1 ]; then
    start_bg static "mdbook build crates/dstar-gateway/book" mdbook build crates/dstar-gateway/book
fi

# Build the pages of all libraries and programs: `doc FOLDER [ARGUMENT...]`. Pages
# with other features need another folder. `--lib --bins` also takes the programs
# of pulsar and stargazer, which have the names of their libraries and are
# otherwise left out; on a package without a library `--lib` is an error.
doc() {
    local folder="$1"
    shift
    local targets=()
    case "$PKG" in
        ""|pulsar|stargazer) targets=(--lib --bins) ;;
    esac
    env RUSTDOCFLAGS="-D warnings" CARGO_PROFILE_DEV_DEBUG=0 \
        cargo doc "${SCOPE[@]}" ${targets[@]+"${targets[@]}"} --no-deps \
        --document-private-items --jobs "$DOC_JOBS" \
        --target-dir "target/doc-gate/$folder" "$@"
}

# ---------- native Apple application gates ----------
# Xcode projects, Swift bindings and frameworks are generated. The frameworks are
# built again before the tests, because an old one could hide that Rust and Swift
# do not fit together. The two apps are built side by side, the commands of one
# app one after the other: they share a build folder.

check_azimuth_generated_plists() {
    local tmp mismatch=0
    tmp=$(mktemp -d "$TMP_DIR/plists.XXXXXX")
    cp apps/azimuth/project.yml apps/azimuth/Signing.xcconfig "$tmp/"
    cp -R apps/azimuth/Shared apps/azimuth/iPad apps/azimuth/iPadTests \
        apps/azimuth/macOS apps/azimuth/Tests apps/azimuth/Driver "$tmp/"
    if ! xcodegen generate --quiet --only-plists \
        --spec "$tmp/project.yml" --project-root "$tmp" --project "$tmp"; then
        rm -rf "$tmp"
        return 1
    fi
    for plist in iPad/Info.plist macOS/Info.plist; do
        if ! cmp -s "$tmp/$plist" "apps/azimuth/$plist"; then
            echo "ERROR: apps/azimuth/$plist is stale. Regenerate it with xcodegen."
            mismatch=1
        fi
    done
    rm -rf "$tmp"
    return "$mismatch"
}

check_lodestar_generated_plists() {
    local tmp mismatch=0
    tmp=$(mktemp -d "$TMP_DIR/plists.XXXXXX")
    cp apps/lodestar/project.yml apps/lodestar/Signing.xcconfig "$tmp/"
    cp -R apps/lodestar/Shared apps/lodestar/iPad apps/lodestar/macOS \
        apps/lodestar/Tests apps/lodestar/Driver apps/lodestar/USBProbe "$tmp/"
    if ! xcodegen generate --quiet --only-plists \
        --spec "$tmp/project.yml" --project-root "$tmp" --project "$tmp"; then
        rm -rf "$tmp"
        return 1
    fi
    for plist in iPad/Info.plist macOS/Info.plist USBProbe/Info.plist; do
        if ! cmp -s "$tmp/$plist" "apps/lodestar/$plist"; then
            echo "ERROR: apps/lodestar/$plist is stale. Regenerate it with xcodegen."
            mismatch=1
        fi
    done
    rm -rf "$tmp"
    return "$mismatch"
}

build_and_test_azimuth() {
    check_azimuth_generated_plists || return 1
    env CARGO_BUILD_JOBS="$XCODE_JOBS" \
        ./crates/azimuth-core/scripts/build-xcframework.sh || return 1
    (cd apps/azimuth && xcodegen generate --quiet --use-cache \
        --cache-path ../../target/xcodegen-cache/azimuth) || return 1
    xcodebuild test \
        -project apps/azimuth/Azimuth.xcodeproj \
        -scheme AzimuthMac \
        -destination 'platform=macOS' \
        -derivedDataPath target/xcode-derived/azimuth \
        -jobs "$XCODE_JOBS" \
        COMPILER_INDEX_STORE_ENABLE=NO || return 1
    xcodebuild build \
        -project apps/azimuth/Azimuth.xcodeproj \
        -scheme AzimuthIPad \
        -destination 'generic/platform=iOS' \
        -derivedDataPath target/xcode-derived/azimuth \
        -jobs "$XCODE_JOBS" \
        COMPILER_INDEX_STORE_ENABLE=NO \
        CODE_SIGNING_ALLOWED=NO \
        CODE_SIGNING_REQUIRED=NO \
        CODE_SIGN_IDENTITY= \
        DEVELOPMENT_TEAM=
}

build_and_test_lodestar() {
    check_lodestar_generated_plists || return 1
    env CARGO_BUILD_JOBS="$XCODE_JOBS" \
        ./crates/lodestar-core/scripts/build-xcframework.sh || return 1
    (cd apps/lodestar && xcodegen generate --quiet --use-cache \
        --cache-path ../../target/xcodegen-cache/lodestar) || return 1
    xcodebuild test \
        -project apps/lodestar/Lodestar.xcodeproj \
        -scheme LodestarMac \
        -destination 'platform=macOS' \
        -derivedDataPath target/xcode-derived/lodestar \
        -jobs "$XCODE_JOBS" \
        COMPILER_INDEX_STORE_ENABLE=NO || return 1
    xcodebuild build \
        -project apps/lodestar/Lodestar.xcodeproj \
        -scheme LodestarIPad \
        -destination 'generic/platform=iOS' \
        -derivedDataPath target/xcode-derived/lodestar \
        -jobs "$XCODE_JOBS" \
        COMPILER_INDEX_STORE_ENABLE=NO \
        CODE_SIGNING_ALLOWED=NO \
        CODE_SIGNING_REQUIRED=NO \
        CODE_SIGN_IDENTITY= \
        DEVELOPMENT_TEAM= || return 1
    xcodebuild build \
        -project apps/lodestar/Lodestar.xcodeproj \
        -scheme USBProbe \
        -destination 'generic/platform=iOS' \
        -derivedDataPath target/xcode-derived/lodestar \
        -jobs "$XCODE_JOBS" \
        COMPILER_INDEX_STORE_ENABLE=NO \
        CODE_SIGNING_ALLOWED=NO \
        CODE_SIGNING_REQUIRED=NO \
        CODE_SIGN_IDENTITY= \
        DEVELOPMENT_TEAM=
}

if [ "$AZIMUTH_APP_GATE" -eq 1 ]; then
    start_bg native "Azimuth macOS tests + iPad/DriverKit build" \
        build_and_test_azimuth
fi
if [ "$LODESTAR_APP_GATE" -eq 1 ]; then
    start_bg native "Lodestar macOS tests + iPad/DriverKit/USBProbe builds" \
        build_and_test_lodestar
fi

# ---------- cargo gates ----------

# The tests have a build folder of their own, so they compile and run while Clippy
# does.
start_bg test \
    "cargo nextest run ${SCOPE[*]} --all-targets" \
    "${TEST_ENV[@]}" CARGO_TARGET_DIR="$TEST_TARGET_DIR" \
    cargo nextest run "${SCOPE[@]}" --all-targets

run "${CLIPPY_ENV[@]}" cargo clippy "${SCOPE[@]}" --all-targets --jobs "$MAIN_JOBS" \
    --target-dir "$CLIPPY_TARGET_DIR" -- -D warnings

# `--all-targets` leaves out a target whose `required-features` are off, and says
# nothing. With all features Clippy also reads the examples and tests that need
# the network.
run "${CLIPPY_ENV[@]}" cargo clippy "${SCOPE[@]}" --all-targets --all-features --jobs "$MAIN_JOBS" \
    --target-dir "$CLIPPY_TARGET_DIR" -- -D warnings

for features in ${FEATURE_SETS[@]+"${FEATURE_SETS[@]}"}; do
    read -r -a words <<<"$features"
    run "${CLIPPY_ENV[@]}" cargo clippy "${words[@]}" --all-targets \
        --jobs "$MAIN_JOBS" --target-dir "$CLIPPY_TARGET_DIR" -- -D warnings
done

# The pages are built while the rest of the tests runs.
if [ "$PARALLEL_DOCS" -eq 1 ]; then
    start_bg docs "cargo doc ${SCOPE[*]}" doc default
    start_bg docs "cargo doc ${SCOPE[*]} --all-features" \
        doc all-features --all-features
fi

# The feature sets use the build folder of the first tests.
join_group test

# nextest runs the tests of all test programs side by side, `cargo test` one
# program after the other. `--all-targets` includes the tests in examples. The
# files in `crates/thd75/probes/` are no Cargo targets, because many write to a
# radio: only the audit of unsafe code reads them.
for features in ${FEATURE_SETS[@]+"${FEATURE_SETS[@]}"}; do
    read -r -a words <<<"$features"
    run "${TEST_ENV[@]}" CARGO_TARGET_DIR="$TEST_TARGET_DIR" \
        cargo nextest run "${words[@]}" --all-targets
done

if [ "$PARALLEL_DOCS" -eq 1 ]; then
    join_group docs
else
    run_named "cargo doc ${SCOPE[*]}" doc default
    run_named "cargo doc ${SCOPE[*]} --all-features" doc all-features --all-features
fi

# ---------- doctests ----------
# nextest does not run doctests. `cargo test --doc` compiles them anew each time
# and takes one package after the other, so the workspace is divided: each part
# starts `cargo test --doc --workspace` with a `rustdoc` that skips the crates of
# the other parts. All parts see the whole workspace, so its features are the
# same in each, and a new member needs no change here.

# Run doctests: `doc_tests FOLDER [ARGUMENT...]`. For a package without a library,
# such as sextant, Cargo ends with "no library targets found"; that alone is no
# failure.
doc_tests() {
    local folder="$1"
    shift
    local out
    if out=$(env CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 \
        cargo test --doc "$@" --target-dir "target/doctest-gate/$folder" 2>&1); then
        printf '%s\n' "$out"
        return 0
    fi
    printf '%s\n' "$out"
    if [[ "$out" == *"no library targets found"* ]]; then
        echo "(this package has no library, so it has no doctests)"
        return 0
    fi
    return 1
}

# One part: its share of the workspace, then its share of the feature sets.
doctest_shard() {
    local shard_idx="$1"
    local shard_count="$2"
    local shard_jobs="$3"
    local folder="shard-$shard_idx"
    local shard_failed=0
    local i
    local words=()

    RUSTDOC="$PWD/.config/doctest-shard-rustdoc.sh" \
        KENWOOD_REAL_RUSTDOC="$DOCTEST_REAL_RUSTDOC" \
        KENWOOD_DOCTEST_SHARD_INDEX="$shard_idx" \
        KENWOOD_DOCTEST_SHARD_COUNT="$shard_count" \
        doc_tests "$folder" --workspace --jobs "$shard_jobs" || shard_failed=1

    for ((i = shard_idx; i < ${#FEATURE_SETS[@]}; i += shard_count)); do
        read -r -a words <<<"${FEATURE_SETS[$i]}"
        doc_tests "$folder" "${words[@]}" --jobs "$shard_jobs" || shard_failed=1
    done

    return "$shard_failed"
}

run_unsharded_doctests() {
    local features
    local words=()
    run_named "cargo test --doc ${SCOPE[*]}" doc_tests scoped "${SCOPE[@]}"
    for features in ${FEATURE_SETS[@]+"${FEATURE_SETS[@]}"}; do
        read -r -a words <<<"$features"
        run_named "cargo test --doc $features" doc_tests scoped "${words[@]}"
    done
}

# Cargo for Windows cannot start the `rustdoc` that divides the workspace, which
# is a shell script, also not in Git Bash.
case "$HOST_KERNEL" in
    CYGWIN*|MINGW*|MSYS*) DOCTEST_SHARDS=1 ;;
esac
if [ "$DOCTEST_SHARDS" -gt "$TOTAL_JOBS" ]; then
    DOCTEST_SHARDS=$TOTAL_JOBS
fi

if [ -n "$PKG" ] || [ "$DOCTEST_SHARDS" -eq 1 ]; then
    run_unsharded_doctests
else
    DOCTEST_REAL_RUSTDOC=${RUSTDOC:-$(command -v rustdoc)}
    for ((shard = 0; shard < DOCTEST_SHARDS; shard++)); do
        start_bg doctest \
            "cargo test --doc --workspace, part $((shard + 1)) of $DOCTEST_SHARDS" \
            doctest_shard "$shard" "$DOCTEST_SHARDS" "$((TOTAL_JOBS / DOCTEST_SHARDS))"
    done
    join_group doctest
fi

# The jobs that were started before Clippy: they are printed last, so that a slow
# Xcode build does not hold back the results of the Rust code.
join_group native
join_group static

# ---------- summary ----------
echo
if [ "$failed" -ne 0 ]; then
    echo "FAILED"
    exit 1
fi
echo "OK"
