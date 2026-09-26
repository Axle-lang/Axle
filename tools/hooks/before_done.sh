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

# Every compile_pass sample this tree changed is held to allocation balance
# here, not only in the whole-corpus sweep: a red sweep nobody runs is how a
# miscompile reached a commit. Only the touched samples, so the hook stays light.
touched=$(git status --porcelain -- 'tests/samples/compile_pass/*.axle' 2>/dev/null \
    | awk '{print $NF}' | grep -v '^$' || true)
axle="$PWD/target/debug/axle"
if [ -n "$touched" ] && [ -x "$axle" ]; then
    scratch="$PWD/target/hook-samples"
    mkdir -p "$scratch"
    index=0
    for sample in $touched; do
        index=$((index + 1))
        exe="$scratch/sample-$index.exe"
        [ -f "$sample" ] || continue
        grep -q '^// EXPECTED_EXIT' "$sample" || continue
        grep -q '^// ALLOC_UNBALANCED' "$sample" && continue
        "$axle" build "$sample" -O 0 --alloc-stats -o "$exe" >/dev/null 2>&1 || {
            echo "alloc balance: $sample does not compile"
            continue
        }
        stats=$(timeout 20 "$exe" 2>&1 >/dev/null | grep 'axle-alloc-stats: allocs=' || true)
        allocs=$(echo "$stats" | sed -n 's/.*stats: allocs=\([0-9]*\).*/\1/p')
        frees=$(echo "$stats" | sed -n 's/.* frees=\([0-9]*\).*/\1/p')
        if [ -z "$allocs" ] || [ "$allocs" != "$frees" ]; then
            echo "alloc balance: $sample — allocs=${allocs:-?} frees=${frees:-?} (crash or leak)"
        fi
    done
    rm -f "$scratch"/sample-*.exe
fi

exit 0
