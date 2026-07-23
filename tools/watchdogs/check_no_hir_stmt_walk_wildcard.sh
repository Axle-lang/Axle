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
# block is NOT exempt. The selective-override idiom (`_ =>
# walk_hir_stmt(...)`) looks safe — descent continues — but for an
# analysis pass it silently gives a NEW statement kind only the
# *generic* descent, never the pass-specific handling the enumerated
# arms carry (the exact hole that let `definite_assignment` skip the
# `catch` path of a `TryCatch`). So a full statement walk inside a
# visit method must enumerate every arm too; a genuinely-fine
# delegating override goes on the one-line-justified ALLOWLIST below.
#
# Same exhaustiveness principle as CONV-003 (codegen dispatchers carry
# no premature `_` arm), applied to the sema statement walkers.

set -uo pipefail

ROOT="${1:-$(pwd)}"
# shellcheck source=tools/lib/test_boundary.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/test_boundary.sh"

SCAN_DIRS=(
    "crates/2-sema/axle_sema/src/hir_passes"
    "crates/2-sema/axle_sema/src/hir_checks"
    "crates/2-sema/axle_sema/src/hir_analyses"
)

# Statement-list rewriters that historically re-emitted unhandled
# statements through a wildcard now ride `axle_hir::HirStmtRewrite`,
# whose exhaustive `walk_stmt_rewrite` lists every variant — so they
# no longer need an exemption. Never add a file here to silence a
# plain analysis walk; make that walk exhaustive instead (or migrate
# it onto `axle_hir::visitor`). A path may be listed here ONLY for a
# genuinely-fine delegating `impl HirVisit*` selective override, with a
# one-line justification on the entry.
#
# The three below are loop-only `visit_stmt` overrides: they act on the
# loop / control statements they name and hand every other kind to the
# exhaustive `walk_hir_stmt(_mut)` for descent — a non-loop statement
# legitimately needs no per-variant handling (contrast
# `definite_assignment`, where a `_ =>` dropped real analysis on
# `TryCatch` / `Defer`). Descent is never dropped here.
ALLOWLIST=(
    "crates/2-sema/axle_sema/src/hir_checks/flow/bool_condition.rs"  # E0001 fires only on condition-bearing statements; rest delegates
    "crates/2-sema/axle_sema/src/hir_analyses/loop_arena_scope/checker.rs"  # arena-escape marks only loop/return/throw shapes; rest delegates
    "crates/2-sema/axle_sema/src/hir_analyses/loop_unroll/mod.rs"    # unroll directive stamps only loop statements; rest delegates
    "crates/2-sema/axle_sema/src/hir_analyses/loop_invariant_divisor.rs"  # pushes loop context on loop statements only; rest delegates to walk_hir_stmt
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
            BEGIN { depth = 0; in_match = 0 }
            NR >= boundary { exit }
            {
                line = $0
                sub(/\/\/.*/, "", line)   # drop line comments

                # `impl HirVisit* / HirVisitMut` bodies are scanned like
                # any other: a wildcard-ended full statement walk there
                # drops a new variant just the same (only the generic
                # `walk_hir_stmt` descent survives, never the enumerated
                # pass-specific handling). GNU awk treats \b as a
                # backspace, so the match anchor relies on the `.kind`
                # suffix instead of a word boundary.
                if (in_match == 0 && line ~ /match[[:space:]]+&?[[:space:]]*(mut[[:space:]]+)?[A-Za-z0-9_.]+\.kind([^A-Za-z0-9_]|$)/) {
                    in_match = 1; match_depth = depth; match_line = NR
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
                    if (loops >= 3 && w == 1) {
                        print match_line
                    }
                    in_match = 0
                }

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
