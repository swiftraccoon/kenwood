#!/usr/bin/env bash
# Checks before a push: the commits that it would publish, here, and the tree on
# Ubuntu and Fedora, in pods of a Kubernetes cluster. Needs kubectl with access
# to the cluster. `lint.sh` checks macOS.
#
# A tool that a pod lacks is a failure, never a skipped check.
set -euo pipefail
cd "$(dirname "$0")"

# Names of the pods this script creates. Keep them in sync with the
# `ci_pod "<name>"` calls below so the cleanup trap can find them.
CI_POD_NAMES=(ci-ubuntu ci-fedora)

# Delete the pods of this script; one that is already gone is no error.
# Without a trailing `&`, so that the API has accepted the deletion when
# the script ends.
cleanup_pods() {
    for n in "${CI_POD_NAMES[@]}"; do
        kubectl delete pod "$n" --grace-period=0 --force --ignore-not-found >/dev/null 2>&1 || true
    done
    rm -f /tmp/kenwood-ci.tar.gz
}

# EXIT covers a normal end and a failure under `set -e`, INT and TERM an
# end from outside. A pod that stays behind runs on.
trap cleanup_pods EXIT INT TERM

failed=0
run() {
    echo "── $* ──"
    if ! "$@"; then failed=1; fi
}

# A pod of a run that was killed would collide with the new one.
cleanup_pods

# --- Commits (local) ---
# Signatures, scopes, sizes and private texts. A finding does not keep the pods
# from checking the tree.
run cargo run --quiet -p workspace-policy -- commits

# --- macOS (local) ---
# echo "========== macOS (local) =========="
# run ./lint.sh

# --- Create tarball ---
echo ""
echo "========== Preparing k8s CI =========="
# The tarball has the tracked files, new files that Git does not ignore, and
# Cargo.lock, which Git ignores but which gives the pods the dependencies of
# this machine. Tests that need an ignored file skip themselves or are
# `#[ignore]`d.
# Omit macOS metadata. On Linux, AppleDouble files named ._*.rs match
# the same glob as the Rust fixtures in the compile-fail tests.
[ -f Cargo.lock ] || cargo generate-lockfile
{ git ls-files --cached --others --exclude-standard -z; printf 'Cargo.lock\0'; } \
    | COPYFILE_DISABLE=1 tar czf /tmp/kenwood-ci.tar.gz --null -T -

ci_pod() {
    local name=$1 image=$2 setup=$3

    echo ""
    echo "========== $name =========="

    # The container has to live until the trap deletes the pod: its end would
    # end every `kubectl exec`, and by default the kubelet starts it again.
    # Errors of kubectl stay visible.
    kubectl run "ci-$name" --image="$image" --restart=Never --command -- sleep infinity
    kubectl wait --for=condition=Ready "pod/ci-$name" --timeout=120s

    kubectl exec "ci-$name" -- mkdir -p /work/kenwood
    kubectl cp /tmp/kenwood-ci.tar.gz "ci-$name:/work/kenwood.tar.gz"
    kubectl exec "ci-$name" -- bash -c "cd /work/kenwood && tar xzf /work/kenwood.tar.gz"

    # What the image needs before the common part, such as rustup on Fedora.
    kubectl exec "ci-$name" -- bash -c "$setup"

    # The first command that fails ends the script in the pod, and `kubectl
    # exec` returns its exit code. This is the last command of the function, so
    # `wait` gets that code; `ci_pod` runs in a subshell and cannot set `failed`
    # itself. A pipe behind a command would hide its exit code.
    #
    # The single quotes are on purpose: the variables expand in the pod.
    # shellcheck disable=SC2016
    kubectl exec "ci-$name" -- bash -c '
        set -eo pipefail
        [ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"
        cd /work/kenwood
        # The build environment of the GitHub Linux workflows. It keeps the
        # target directory small, which is on ephemeral storage: a node that
        # runs out of it evicts the pod that uses the most.
        export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=line-tables-only
        step() { echo "--- $1 ---"; shift; "$@"; }

        # What neither image has:
        #   libasound2-dev, alsa-lib-devel: the sound output of sextant.
        #   build-essential, cmake: the Unicorn engine. Fedora has them from
        #     its own part.
        #   e2fsprogs: the ext4 images of a test.
        #   git: cargo-deny clones the RustSec database, and tests ask Git
        #     which files it ignores.
        #   perl-Digest-SHA: shasum, for the hardware-audit example.
        if command -v apt-get >/dev/null 2>&1; then
            apt-get update >/dev/null
            apt-get install -y build-essential cmake e2fsprogs libasound2-dev git >/dev/null
        elif command -v dnf >/dev/null 2>&1; then
            dnf install -y alsa-lib-devel e2fsprogs git perl-Digest-SHA >/dev/null
        fi

        # The minimal profile on Fedora has no Clippy.
        rustup component add clippy >/dev/null

        # cargo-binstall takes the released binaries of the tools and builds
        # one from source only if its platform has none.
        curl -L --proto "=https" --tlsv1.2 -sSf https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh | bash
        cargo binstall -y cargo-audit cargo-deny cargo-machete

        # Every command covers the whole workspace, so a new crate needs no
        # change here.
        step "clippy workspace"      cargo clippy --workspace --all-targets -- -D warnings
        # `--all-targets` silently skips a target whose `required-features`
        # are off, such as an example that needs the network.
        step "clippy all-features"   cargo clippy --workspace --all-targets --all-features -- -D warnings
        step "test workspace"        cargo test --workspace
        # Each feature set of the policy file by itself. The words of a set
        # are separate arguments, hence no quotation marks around it.
        cargo run --quiet -p workspace-policy -- features >/work/feature-sets
        while read -r -u 3 features; do
            step "clippy $features"  cargo clippy $features --all-targets -- -D warnings
            step "test $features"    cargo test $features
        done 3</work/feature-sets
        step "test ext4 comparison"  cargo test -p tmd750-fw-cli --test commands -- --ignored --exact compare_disposable_ext4_images
        # `--lib --bins` includes a binary with the name of its library, which
        # Cargo otherwise omits. The two sets of pages need separate folders.
        step "doc workspace"         env RUSTDOCFLAGS="-D warnings" cargo doc --workspace --lib --bins --no-deps --document-private-items --target-dir target/doc-gate/default
        step "doc all-features"      env RUSTDOCFLAGS="-D warnings" cargo doc --workspace --lib --bins --no-deps --document-private-items --all-features --target-dir target/doc-gate/all-features
        step "audit"                 cargo audit --file Cargo.lock
        step "deny"                  cargo deny check
        # trybuild makes crates under `target/` that list every
        # dev-dependency and use few. Without a `.git` in the pod,
        # cargo-machete does not know that the folder is ignored.
        step "machete"               cargo machete --skip-target-dir .
    ' 2>&1
}

ci_pod "ubuntu" "rust:1.99.1" "" &
UBUNTU_PID=$!

ci_pod "fedora" "fedora:latest" "
    set -eo pipefail
    # The image has neither a compiler nor rustup.
    #
    # A package that is new on some mirrors only fails to verify; new
    # metadata often comes from another mirror.
    n=0
    until dnf install -y gcc gcc-c++ make cmake; do
        n=\$((n + 1))
        [ \"\$n\" -ge 3 ] && { echo 'dnf install failed after 3 attempts'; exit 1; }
        echo \"dnf retry \$n of 3\"
        dnf clean metadata
        sleep 5
    done
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --profile minimal --default-toolchain 1.99.1
    source \$HOME/.cargo/env
" &
FEDORA_PID=$!

# `wait` returns the exit code of a pod. With `||`, `set -e` does not end the
# script before the second pod has finished.
wait "$UBUNTU_PID" || failed=1
wait "$FEDORA_PID" || failed=1

echo ""
if [ "$failed" -ne 0 ]; then
    echo "========== CI FAILED =========="
    exit 1
fi
echo "========== CI PASSED (Ubuntu + Fedora) =========="
