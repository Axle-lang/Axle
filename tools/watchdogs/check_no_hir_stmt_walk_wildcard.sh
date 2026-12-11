#!/usr/bin/env bash
# Reject a non-exhaustive hand-rolled HIR *statement walk*, in either
# of the two ways it can be spelled: a `match` ended by a wildcard arm,
# or a chain of `if let HirStmtKind::…` arms.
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
# The second spelling has no wildcard to find because it has no
# `match`: a run of `if let HirStmtKind::… = &stmt.kind { … }` /
# `} else if let HirStmtKind::… ` arms falls off its own end for every
# kind it does not name, which is exactly what a `_ => {}` does — and
# invisibly, since the wildcard-scanner has nothing to scan. Rewriting
# a flagged `match` as such a chain therefore does not fix the walk, it
# only hides it, so the chain form carries the same trigger: ≥2 if-let
# arms in one function mentioning ≥3 of the five loop variants.
#
# Same exhaustiveness principle as CONV-003 (codegen dispatchers carry
# no premature `_` arm), applied to the sema statement walkers.

set -uo pipefail

ROOT="${1:-$(pwd)}"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/test_boundary.sh"

SCAN_DIRS=(
    "crates/2-sema/axle_sema_passes/src/hir_passes"
    "crates/2-sema/axle_sema_passes/src/hir_checks"
    "crates/2-sema/axle_sema_passes/src/hir_analyses"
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
    "crates/2-sema/axle_sema_passes/src/hir_checks/flow/bool_condition.rs"  # E0001 fires only on condition-bearing statements; rest delegates
    "crates/2-sema/axle_sema_passes/src/hir_analyses/memory/loop_arena_scope/checker.rs"  # arena-escape marks only loop/return/throw shapes; rest delegates
    "crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_unroll/mod.rs"    # unroll directive stamps only loop statements; rest delegates
    "crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/loop_invariant_divisor.rs"  # pushes loop context on loop statements only; rest delegates to walk_hir_stmt
)

# One list, one regions pass, two scans. Each scan is a brace-depth walk over
# lines, so it runs once over the whole list rather than once per file.
mapfile -t FILES < <(
    for dir in "${SCAN_DIRS[@]}"; do
        abs="${ROOT}/${dir}"
        [[ -d "$abs" ]] && find "$abs" -name '*.rs' -type f 2>/dev/null
    done | sort
)

KEPT=()
for file in "${FILES[@]}"; do
    rel="${file#"$ROOT/"}"
    skip=0
    for w in "${ALLOWLIST[@]}"; do
        [[ "$rel" == "$w" ]] && skip=1 && break
    done
    ((skip == 0)) && KEPT+=("$file")
done

found=0
if ((${#KEPT[@]} > 0)); then
    REGIONS=$(mktemp)
    trap 'rm -f "$REGIONS"' EXIT
    test_regions_bulk "${KEPT[@]}" >"$REGIONS"

    scan() {
        printf '%s\0' "${KEPT[@]}" | xargs -0 awk -v regfile="$REGIONS" "${BOUNDARY_PROLOGUE}$1" || true
    }

    # A `match` on `*.kind` that covers ≥3 loop variants and ends in a wildcard.
    hits=$(scan '
            function nbraces(s, ch,   n, i, c) {
                n = 0
                for (i = 1; i <= length(s); i++) {
                    c = substr(s, i, 1)
                    if (c == ch) n++
                }
                return n
            }
            FNR == 1 { depth = 0; in_match = 0 }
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
                    in_match = 1; match_depth = depth; match_line = FNR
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
                        printf "%s:%d\n", FILENAME, match_line
                    }
                    in_match = 0
                }

                depth = newdepth
            }
        ')

    # The same non-exhaustive walk, spelled without a `match`: a run of
    # `if let HirStmtKind::… = …` / `} else if let HirStmtKind::…` arms. There is
    # no wildcard to find because there is no `match` — falling off the end of
    # the chain IS the wildcard, and it is invisible to the scanner above. A new
    # `HirStmtKind` is skipped just as silently, with no compile error.
    #
    # Trigger: the same signature the `match` half uses — a function whose
    # if-let arms mention ≥3 of the five loop variants, which is what tells a
    # full statement walk apart from a targeted router over a handful of named
    # kinds.
    chain_hits=$(scan '
            function nbraces(s, ch,   n, i, c) {
                n = 0
                for (i = 1; i <= length(s); i++) {
                    c = substr(s, i, 1)
                    if (c == ch) n++
                }
                return n
            }
            FNR == 1 { depth = 0; in_fn = 0; pending_fn = 0 }
            {
                line = $0
                sub(/\/\/.*/, "", line)

                # A signature rustfmt wrapped opens its body on a later
                # line, so the brace is tracked separately from the `fn`.
                if (in_fn == 0 && line ~ /(^|[^A-Za-z0-9_])fn[[:space:]]+[A-Za-z0-9_]+/) {
                    pending_fn = 1; pending_line = FNR
                }
                if (in_fn == 0 && pending_fn == 1 && line ~ /\{/) {
                    in_fn = 1; fn_depth = depth; fn_line = pending_line
                    pending_fn = 0
                    arms = 0; sw = 0; sdw = 0; sfl = 0; sfo = 0; sfi = 0
                }

                if (in_fn == 1 && line ~ /if[[:space:]]+let[[:space:]]+[^=]*HirStmtKind::/) {
                    arms++
                    if (line ~ /HirStmtKind::While\(/)   sw = 1
                    if (line ~ /HirStmtKind::DoWhile\(/) sdw = 1
                    if (line ~ /HirStmtKind::ForLoop\(/) sfl = 1
                    if (line ~ /HirStmtKind::ForOf\(/)   sfo = 1
                    if (line ~ /HirStmtKind::ForIn\(/)   sfi = 1
                }

                newdepth = depth + nbraces(line, "{") - nbraces(line, "}")

                if (in_fn == 1 && newdepth <= fn_depth) {
                    loops = sw + sdw + sfl + sfo + sfi
                    if (arms >= 2 && loops >= 3) {
                        printf "%s:%d\n", FILENAME, fn_line
                    }
                    in_fn = 0
                }

                depth = newdepth
            }
        ')

    if [[ -n "$hits" ]]; then
        printf '%s\n' "$hits" | sed -E "s#^${ROOT}/##; s#\$#: statement walk with a wildcard arm#"
        found=1
    fi
    if [[ -n "$chain_hits" ]]; then
        printf '%s\n' "$chain_hits" | sed -E "s#^${ROOT}/##; s#\$#: statement walk as a non-exhaustive if-let chain#"
        found=1
    fi
fi

if [[ $found -ne 0 ]]; then
    echo
    echo "A hand-rolled HIR statement walk (covering ≥3 loop variants) must"
    echo "enumerate every HirStmtKind, whichever way it is spelled: a"
    echo "\`match\` on \`*.kind\` must carry no wildcard arm, and a chain of"
    echo "\`if let HirStmtKind::…\` arms is non-exhaustive by construction —"
    echo "falling off the end of the chain IS the wildcard. Either way a"
    echo "HirStmtKind added later is silently skipped with no compile"
    echo "error. Enumerate every arm in a \`match\` so the compiler breaks"
    echo "the build instead (CONV-003 applied to sema), or migrate the pass"
    echo "onto axle_hir::visitor and delegate descent to walk_hir_stmt."
    exit 1
fi
