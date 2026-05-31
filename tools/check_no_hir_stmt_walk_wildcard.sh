#!/usr/bin/env bash
# Reject a wildcard arm inside a hand-rolled HIR *statement walk*.
#
# A pass that recurses through the statement tree with
# `match &stmt.kind { … }` and terminates it with a wildcard
# (`_ => {}`, `_ => false`, …) silently drops any `HirStmtKind`
# variant added later: no compile error, no diagnostic — just a
# subtree the pass never visits (a missed analysis fact or a dropped
# optimisation). The central `axle_hir::visitor` walk is exhaustive
# by construction; a hand-rolled walk must be too.
#
# This gate does NOT forbid hand-rolled walks. It forbids the
# *wildcard*: a statement-kind `match` that mentions ≥3 loop variants
# (`While|DoWhile|ForLoop|ForOf|ForIn`) — the signature of a full
# statement walk — must enumerate every arm so the Rust compiler
# breaks the build when a variant is added. Narrow single-purpose
# matches (predicates, one-variant unpackers) are untouched: they
# mention fewer than 3 loop variants.
#
# A `match` lexically inside an `impl HirVisit` / `impl HirVisitMut`
# block is exempt: there the wildcard is the correct selective-override
# idiom — descent continues through `walk_hir_stmt`, so nothing is
# dropped.
#
# Same exhaustiveness principle as CONV-003 (codegen dispatchers carry
# no premature `_` arm), applied to the sema statement walkers.

set -uo pipefail

ROOT="${1:-$(pwd)}"
# shellcheck source=tools/lib/test_boundary.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/test_boundary.sh"

SCAN_DIRS=(
    "crates/axle_sema/src/hir_passes"
    "crates/axle_sema/src/hir_checks"
    "crates/axle_sema/src/hir_analyses"
)

# Correctness-critical passes whose wildcard performs the uniform
# passthrough of a statement (e.g. refcount insertion re-emits every
# unhandled statement verbatim). Left for a dedicated change rather
# than mechanically enumerated. Never add a file here to silence a
# plain analysis walk — make that walk exhaustive instead.
ALLOWLIST=(
    'crates/axle_sema/src/hir_passes/refcount_balance.rs'
)

found=0
for dir in "${SCAN_DIRS[@]}"; do
    abs="${ROOT}/${dir}"
    [[ -d "$abs" ]] || continue
    while IFS= read -r file; do
        rel="${file#"$ROOT/"}"

        skip=0
        for w in "${ALLOWLIST[@]}"; do
            [[ "$rel" == "$w" ]] && skip=1 && break
        done
        [[ $skip -eq 1 ]] && continue

        boundary="$(test_boundary_line "$file")"

        hits="$(awk -v boundary="$boundary" '
            function nbraces(s, ch,   n, i, c) {
                n = 0
                for (i = 1; i <= length(s); i++) {
                    c = substr(s, i, 1)
                    if (c == ch) n++
                }
                return n
            }
            BEGIN { depth = 0; in_impl = 0; impl_depth = 0; in_match = 0 }
            NR >= boundary { exit }
            {
                line = $0
                sub(/\/\/.*/, "", line)   # drop line comments

                # GNU awk treats \b as a backspace, not a word boundary,
                # so anchoring relies on the literal `::` prefix, the
                # `.kind` suffix, and the `HirVisit` substring (which
                # also covers `HirVisitMut`) instead.
                if (in_impl == 0 && line ~ /impl([[:space:]<].*)?HirVisit/) {
                    in_impl = 1; impl_depth = depth
                }

                if (in_match == 0 && line ~ /match[[:space:]]+&?[[:space:]]*(mut[[:space:]]+)?[A-Za-z0-9_.]+\.kind([^A-Za-z0-9_]|$)/) {
                    in_match = 1; match_depth = depth; match_line = NR
                    match_in_impl = in_impl
                    w = 0; sw = 0; sdw = 0; sfl = 0; sfo = 0; sfi = 0
                }

                if (in_match == 1) {
                    if (line ~ /HirStmtKind::While\(/)   sw = 1
                    if (line ~ /HirStmtKind::DoWhile\(/) sdw = 1
                    if (line ~ /HirStmtKind::ForLoop\(/) sfl = 1
                    if (line ~ /HirStmtKind::ForOf\(/)   sfo = 1
                    if (line ~ /HirStmtKind::ForIn\(/)   sfi = 1
                    # Only a wildcard at the statement-match arm level
                    # (depth == match_depth + 1) is the catch-all; a
                    # `_ =>` inside a nested match (e.g. on a
                    # HirForPattern) sits deeper and is legitimate.
                    if (depth == match_depth + 1 &&
                        line ~ /(^|[^A-Za-z0-9_])_[[:space:]]+(=>|if[[:space:]])/) w = 1
                }

                newdepth = depth + nbraces(line, "{") - nbraces(line, "}")

                if (in_match == 1 && newdepth <= match_depth) {
                    loops = sw + sdw + sfl + sfo + sfi
                    if (loops >= 3 && w == 1 && match_in_impl == 0) {
                        print match_line
                    }
                    in_match = 0
                }
                if (in_impl == 1 && newdepth <= impl_depth) in_impl = 0

                depth = newdepth
            }
        ' "$file")"

        if [[ -n "$hits" ]]; then
            while IFS= read -r ln; do
                echo "${rel}:${ln}: statement walk with a wildcard arm"
            done <<< "$hits"
            found=1
        fi
    done < <(find "$abs" -name '*.rs' -type f 2>/dev/null)
done

if [[ $found -ne 0 ]]; then
    echo
    echo "A hand-rolled HIR statement walk (a match on \`*.kind\` covering"
    echo "≥3 loop variants) must NOT end in a wildcard arm: a HirStmtKind"
    echo "added later would be silently skipped. Enumerate every arm so"
    echo "the compiler breaks the build instead (CONV-003 applied to"
    echo "sema), or migrate the pass onto axle_hir::visitor and delegate"
    echo "descent to walk_hir_stmt."
    exit 1
fi
