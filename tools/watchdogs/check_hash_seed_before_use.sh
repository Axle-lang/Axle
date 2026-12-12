#!/usr/bin/env bash
# The hash-seed gate — keep the seed's two halves wired to the same predicate.
#
# `@axle_hash_seed_lo` / `_hi` are two module-local `i64` globals carrying the
# process-random 128-bit hash key. Every `hash_key` site LOADS them; only
# `main`'s prologue STORES them. Nothing ties the two together but a flag on
# the HIR, and when that flag answered for the wrong population the globals
# were loaded six times and stored nowhere: every hash keyed against zero, the
# HashDoS resistance the containers advertise was absent, and — an `internal`
# global with no store being a constant to LLVM — one GlobalOpt run would have
# frozen the zero permanently. No crash, no diagnostic, no wrong answer.
#
# The previous spelling of this gate grepped the prologue emitter for the
# identifier `emit_hash_seed_init`. The identifier was there the whole time;
# the call behind it was gated on a flag nothing set. So the checks below are
# about the predicate, not the identifier:
#
#   1. The flag deciding the store is written by a whole-program HIR analysis,
#      never by an AST-lowering site. A lowering site cannot see a `hash_key`
#      call inside a stdlib container template, whose body is cloned from
#      `stdlib_meta.bin` and never crosses the lowerer — that blindness is the
#      exact shape of the bug this gate exists for.
#   2. The analysis is registered in the analyses schedule; an unscheduled
#      analysis leaves the flag on its unset default, the unsafe direction.
#   3. `main`'s prologue still emits the store.
#   4. No pre-main static initialiser (`llvm.global_ctors`) can reach a hash
#      before the prologue runs.
#
# Every file or folder a check reads must exist: a rename that left a check
# with nothing to look at would otherwise print OK over a gate that is blind,
# so an absent target is a failure of its own.
#
# What this gate deliberately does NOT do is read emitted IR: every `*.ll` in
# a work tree is git-ignored `--emit` scratch describing whichever compiler
# produced it. The "a module that loads the seed also stores it" property is
# asserted end-to-end, on a running binary, by
# tests/samples/compile_pass/collections/hashmap_seed_is_process_random.axle —
# which exits 5 when the key is zero.

set -euo pipefail

ROOT="${1:-$(pwd)}"
# The analyses live in the passes crate; a stray writer could sit in any sema
# crate, the lowering included, so the writer scan reads all of them.
SEMA="${ROOT}/crates/2-sema/axle_sema_passes/src"
SEMA_CRATES="${ROOT}/crates/2-sema"
# The prologue is the lowering's; a static initialiser could be written by any
# crate of the back end, so that scan reads the whole folder.
LOWERING="${ROOT}/crates/3-codegen/axle_codegen_lowering/src"
BACK_END="${ROOT}/crates/3-codegen"

fail=0

# A check whose target is gone cannot say anything about the tree.
blind() {
    echo "[FORBIDDEN — the hash-seed gate cannot find ${1#"$ROOT/"}; the gate is blind]"
    echo "  A moved or renamed target must be followed here, not skipped."
    fail=1
}

# ── 1. The flag's writer is an analysis, not a lowering site ──────────
if [[ ! -d "${SEMA}/hir_analyses" ]]; then
    blind "${SEMA}/hir_analyses"
else
    # rustfmt never breaks between an assignment's LHS and its `=`, so this
    # one-line pattern matches the formatted shape of every write.
    writers=$(grep -rnE '(uses_hash_key[[:space:]]*=[^=]|\.set_uses_hash_key\()' "$SEMA_CRATES" --include='*.rs' || true)
    if [[ -z "$writers" ]]; then
        echo "[FORBIDDEN — HirProgram::uses_hash_key has no writer in sema]"
        echo "  The flag keeps its unset default, so codegen never emits the seed"
        echo "  store and every hash keys against 0."
        fail=1
    fi
    # The home is the one analysis file; a second writer elsewhere in the
    # analyses folder is a second door on the same flag.
    lowering_writers=$(printf '%s\n' "$writers" | grep -vE '/hir_analyses/([^:]*/)?hash_key_usage\.rs:' || true)
    if [[ -n "$lowering_writers" ]]; then
        echo "[FORBIDDEN — uses_hash_key written outside hir_analyses/…/hash_key_usage.rs]"
        printf '%s\n' "$lowering_writers" | sed "s#${ROOT}/#  #"
        echo "  A lowering-site flip answers only for a hash_key the user source"
        echo "  spells. The containers' calls arrive by template instantiation from"
        echo "  stdlib_meta.bin and never cross the lowerer, so the flag reads false"
        echo "  for every HashMap in existence. Derive the flag from the final HIR"
        echo "  in hir_analyses/effects/hash_key_usage.rs instead."
        fail=1
    fi

    # ── 2. The analysis is scheduled ──────────────────────────────────
    schedule="${SEMA}/hir_analyses/schedule.rs"
    if [[ ! -f "$schedule" ]]; then
        blind "$schedule"
    elif ! grep -q 'hash_key_usage' "$schedule"; then
        echo "[FORBIDDEN — hash_key_usage is not in the analyses schedule] ${schedule#"$ROOT/"}"
        echo "  An unscheduled analysis never writes the flag, which keeps its"
        echo "  unset default — the direction that ships a zero key."
        fail=1
    fi
fi

# ── 3. main's prologue emits the store ────────────────────────────────
PROLOGUE="${LOWERING}/functions/emit_body.rs"
if [[ ! -f "$PROLOGUE" ]]; then
    blind "$PROLOGUE"
elif ! grep -q 'emit_hash_seed_init' "$PROLOGUE"; then
    echo "[FORBIDDEN — hash seed init dropped from main prologue] ${PROLOGUE#"$ROOT/"}"
    echo "  Every hash_key would read key=0 (predictable, HashDoS-vulnerable)."
    fail=1
fi

# ── 4. Nothing runs before the prologue ───────────────────────────────
if [[ ! -d "$BACK_END" ]]; then
    blind "$BACK_END"
else
    ctors=$(grep -rnE 'global_ctors|llvm\.global_ctors' "$BACK_END" \
        --include='*.rs' || true)
    if [[ -n "$ctors" ]]; then
        echo "[FORBIDDEN — static initialiser emitted; runs before the hash seed is set]"
        printf '%s\n' "$ctors" | sed "s#${ROOT}/#  #"
        echo "  A pre-main constructor can reach hash_key before @axle_hash_seed_lo/_hi"
        echo "  is written. Add an explicit seed re-init hook before relaxing this guard."
        fail=1
    fi
fi

if (( fail == 1 )); then
    exit 1
fi

echo "OK: the hash seed store is driven by a whole-program analysis and emitted in main's prologue."
