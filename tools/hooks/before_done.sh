#!/usr/bin/env bash
# The two checks that are cheap and that a session gets wrong silently, run at
# the moment a session is about to call the work finished.
#
# Advisory by construction — it prints and exits 0. A blocking hook that a
# mid-refactor tree cannot satisfy wedges the session instead of correcting it,
# and the gain here is the timing, not the veto: the findings land where the
# claim "done" is about to be made.
#
# Scoped to what a full run costs a few seconds. The corpus-wide suites
# (`cargo test --workspace`, the watchdogs, the 211-sample corpus) stay a
# deliberate act — CONTRIBUTING's definition of done.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.." || exit 0

# A turn that touched no Rust has nothing here to say, and paying six seconds
# to say it would make the hook the thing somebody removes.
git status --porcelain -- '*.rs' 2>/dev/null | grep -q . || exit 0

out=$(cargo fmt --all -- --check 2>&1) || {
    echo "unformatted — run \`cargo fmt --all\`:"
    echo "$out" | grep '^Diff in' | sed 's/^/  /' | sort -u | head -20
}

# Its own target directory: the hook fires at the end of a turn whatever else
# is running, and on Windows a running executable cannot be replaced. Built into
# the shared `target/debug`, the lint binary the hook is executing is the file a
# concurrent `cargo test --workspace` must relink, and that build fails with
# "failed to remove file". A separate directory costs one first build and
# removes the collision outright.
out=$(CARGO_TARGET_DIR="$PWD/target/hook" cargo run -q -p axle_internal_lint 2>&1) || {
    echo "axle_internal_lint (CONVENTIONS, on the syntax tree):"
    echo "$out" | head -40
}

exit 0
