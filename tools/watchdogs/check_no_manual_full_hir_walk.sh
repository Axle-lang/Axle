#!/usr/bin/env bash
# Reject a hand-rolled, full HIR *statement walk* that neither rides
# the central visitor nor delegates descent to it.
#
# `check_no_hir_stmt_walk_wildcard.sh` catches the *wildcard* form (a
# `_ => …` that silently swallows new variants). This gate is stricter:
# it flags a statement-kind `match` that covers ≥4 loop variants
# (`While|DoWhile|ForLoop|ForOf|ForIn`) — the signature of a full
# statement walk — *even when fully enumerated*, because re-implementing
# the descent skeleton by hand duplicates `axle_hir::visitor` and drifts
# from it. Such passes should `impl HirVisit` / `HirVisitMut` /
# `HirStmtRewrite` (and delegate the uninteresting arms to
# `walk_hir_stmt` / `walk_hir_stmt_mut` / `walk_stmt_rewrite`) so the one
# exhaustive walker stays the single source of descent truth.
#
# Two escapes keep legitimate code quiet:
#   * a `match` lexically inside an `impl HirVisit* / HirStmtRewrite`
#     block — the selective-override idiom, descent already canonical;
#   * a `match` whose body calls `walk_hir_stmt` / `walk_hir_stmt_mut` /
#     `walk_stmt_rewrite` — it delegates descent rather than re-rolling it.
#
# A small allowlist covers the genuinely-manual analyses that cannot be
# a plain visitor: control-/data-flow walkers that thread state or stop
# at boundaries the uniform walker would cross (termination, ownership
# flow, tail position, loop-shape detectors). Never add a file here to
# silence a plain stamping walk — migrate it onto the visitor instead.
#
# Scope limits (only line comments are stripped, not /* … */ blocks):
# a block comment that mentions `walk_hir_stmt` inside a match body would
# read as a delegation and suppress the flag, and an `impl<T: HirVisit>`
# (trait-bound generic on a struct impl) would read as a visitor impl.
# No code in the scanned dirs hits either today; keep walker names out
# of block comments inside a hand-rolled match.

set -uo pipefail

ROOT="${1:-$(pwd)}"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/test_boundary.sh"

SCAN_DIRS=(
    "crates/2-sema/axle_sema_lowering/src/hir_builder"
    "crates/2-sema/axle_sema_passes/src/hir_passes"
    "crates/2-sema/axle_sema_passes/src/hir_checks"
    "crates/2-sema/axle_sema_passes/src/hir_analyses"
)

# Genuinely-manual walks that cannot be expressed as a plain visitor:
# each threads control-/data-flow state or deliberately stops at a
# boundary the canonical walk would cross. All are exhaustively
# enumerated (no wildcard), so a new HirStmtKind still breaks their
# build.
ALLOWLIST=(
    # Dominance elision: threads the set of proofs seen on the way down;
    # a control construct is a barrier that clears it, so the match is a
    # per-kind classifier of what keeps the set alive, not a descent.
    'crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/bounds_dom.rs'
    # Reachability: "does this statement fall through?" — needs
    # position-aware control flow, not a uniform node visit.
    'crates/2-sema/axle_sema_passes/src/hir_checks/flow/reachable_return.rs'
    # Ownership lattice flow: threads a per-binding state with join /
    # meet at branch points.
    'crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/walk/stmt.rs'
    # Tail-call detection: intentionally partial (only the constructs
    # that can host a tail position).
    'crates/2-sema/axle_sema_passes/src/hir_analyses/effects/tail_call.rs'
    # Per-loop arena-scope: threads the visible-locals set, cloned per loop
    # body, and hands each loop to its two readers — one skeleton both ride,
    # so a loop that only one of them reached cannot exist.
    'crates/2-sema/axle_sema_passes/src/hir_analyses/memory/loop_arena_scope/scopes.rs'
    # Arena-origin collectors: `collect_block_decls` deliberately stops at
    # loop bodies — a local declared inside a nested loop cannot be the
    # lvalue of an assignment in the outer body, and descending would
    # over-approximate `body_locals` and mark an escaping write safe.
    'crates/2-sema/axle_sema_passes/src/hir_analyses/memory/loop_arena_scope/origin.rs'
    # Loop-shape: `stmt_has_outer_continue` deliberately returns false
    # at nested-loop boundaries (each swallows its own `continue`).
    'crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_shape.rs'
    # nonneg pre-pass: threads the accumulating non-negative-local set.
    'crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/index_signedness/nonneg.rs'
    # Value-range interpreter: a flow-sensitive abstract interpreter that
    # threads a `LocalId → Interval` environment, joins it at branch
    # merges, and drives loop bodies to a widened fixpoint — control-/
    # data-flow state a uniform node visit cannot carry.
    'crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/range/interp.rs'
    # Loop-unroll heuristic detectors: bounded predicate walks that
    # stop at the first match / nested-loop boundary.
    'crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_unroll/nested.rs'
    'crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_unroll/random_access.rs'
    # Self-tail-recursion → loop: both the detection count and the
    # rewrite deliberately descend through `if` branches only and stop
    # at loop / try / synchronized / defer boundaries — a tail `return`
    # there must stay a real call (a `continue` would target the wrong
    # loop or skip finalisation), the exact boundary a uniform walk
    # would cross.
    'crates/2-sema/axle_sema_passes/src/hir_passes/loops/self_tail_call/mod.rs'
    'crates/2-sema/axle_sema_passes/src/hir_passes/loops/self_tail_call/rewrite.rs'
    'crates/2-sema/axle_sema_passes/src/hir_passes/loops/self_tail_call/transform.rs'
    # Purity/effect walker: threads `observed_side_effect` / `has_free` /
    # `has_sync` and deliberately stops at every branch / loop boundary
    # (any such construct is conservatively impure without descending —
    # only `synchronized` recurses), the exact boundary the canonical
    # walk would cross.
    'crates/2-sema/axle_sema_passes/src/hir_analyses/effects/purity.rs'
    # Exhaustive release classification (CONV-003): `released_field` names
    # every statement kind to decide whether a field release is visible,
    # and descends nothing.
    'crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/frame/release_nulling.rs'
    # Flow-sensitive local reclaim: the descent is `axle_sema_facts::cfg::descent`;
    # the two matches name which statement forms the pass admits and what a
    # leaf does to the slot lattice, and descend nothing.
    'crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/reclaim/local_cfg.rs'
    # LICM hoist: names the four loop kinds to decide which header slots and
    # which entry rule each one carries, and descends nothing — the walker it
    # rides does the descent.
    'crates/2-sema/axle_sema_passes/src/hir_passes/loops/licm/rewrite.rs'
)

# One list, one regions pass, one scan. The scan is a brace-depth walk over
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

    hits=$(printf '%s\0' "${KEPT[@]}" | xargs -0 awk -v regfile="$REGIONS" \
        "${BOUNDARY_PROLOGUE}"'
            function nbraces(s, ch,   n, i, c) {
                n = 0
                for (i = 1; i <= length(s); i++) {
                    c = substr(s, i, 1)
                    if (c == ch) n++
                }
                return n
            }
            FNR == 1 { depth = 0; in_impl = 0; impl_depth = 0; in_match = 0 }
            {
                line = $0
                sub(/\/\/.*/, "", line)   # drop line comments

                if (in_impl == 0 && line ~ /impl([[:space:]<].*)?(HirVisit|HirStmtRewrite)/) {
                    in_impl = 1; impl_depth = depth
                }

                if (in_match == 0 && line ~ /match[[:space:]]+&?[[:space:]]*(mut[[:space:]]+)?[A-Za-z0-9_.]+\.kind([^A-Za-z0-9_]|$)/) {
                    in_match = 1; match_depth = depth; match_line = FNR
                    match_in_impl = in_impl
                    sw = 0; sdw = 0; sfl = 0; sfo = 0; sfi = 0; delegates = 0
                }

                if (in_match == 1) {
                    # A loop arm counts only when it binds its payload: a walk
                    # descends into the body it binds, while an exhaustive
                    # classifier (`While(_)`) names the variant to discard it.
                    if (line ~ /HirStmtKind::While\([^_)]/)   sw = 1
                    if (line ~ /HirStmtKind::DoWhile\([^_)]/) sdw = 1
                    if (line ~ /HirStmtKind::ForLoop\([^_)]/) sfl = 1
                    if (line ~ /HirStmtKind::ForOf\([^_)]/)   sfo = 1
                    if (line ~ /HirStmtKind::ForIn\([^_)]/)   sfi = 1
                    # Delegating descent to the canonical walker is the
                    # blessed escape — the match is a selective override,
                    # not a re-rolled skeleton.
                    if (line ~ /walk_hir_stmt(_mut)?\(/ || line ~ /walk_stmt_rewrite\(/) delegates = 1
                }

                newdepth = depth + nbraces(line, "{") - nbraces(line, "}")

                if (in_match == 1 && newdepth <= match_depth) {
                    loops = sw + sdw + sfl + sfo + sfi
                    if (loops >= 4 && match_in_impl == 0 && delegates == 0) {
                        printf "%s:%d\n", FILENAME, match_line
                    }
                    in_match = 0
                }
                if (in_impl == 1 && newdepth <= impl_depth) in_impl = 0

                depth = newdepth
            }
        ' || true)

    if [[ -n "$hits" ]]; then
        printf '%s\n' "$hits" | sed -E "s#^${ROOT}/##; s#\$#: hand-rolled full HIR statement walk#"
        found=1
    fi
fi

if [[ $found -ne 0 ]]; then
    echo
    echo "A full HIR statement walk (a match on \`*.kind\` covering ≥4 loop"
    echo "variants) should ride axle_hir::visitor: implement HirVisit /"
    echo "HirVisitMut / HirStmtRewrite and delegate the uninteresting arms"
    echo "to walk_hir_stmt / walk_hir_stmt_mut / walk_stmt_rewrite, so the"
    echo "central exhaustive walker stays the single source of descent."
    echo "If the pass genuinely threads control-/data-flow state and"
    echo "cannot be a plain visitor, add it to the ALLOWLIST with a reason."
    exit 1
fi
