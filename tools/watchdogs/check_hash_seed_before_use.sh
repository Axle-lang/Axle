#!/usr/bin/env bash
# Freeze the hash-seed ordering invariant: every `hash_key` lowering
# reads `@axle_hash_seed_lo/_hi`, which is written exactly once by
# `emit_hash_seed_init` from `main`'s prologue. Any `hash_key` reached
# before that store observes key=0 — a fully predictable, HashDoS-
# vulnerable digest.
#
# The invariant holds today by construction: `main` is the sole entry
# point and Axle emits no pre-main execution. This guard fails the
# build the moment that stops being true, so the seed-before-use
# assumption is never silently broken.
#
# Two structural checks (production codegen only):
#   1. `emit_hash_seed_init` is still invoked from the main-prologue
#      emitter (`functions/emit_body.rs`). If the call vanishes, the
#      seed globals stay zero and every keyed hash is predictable.
#   2. No LLVM static-initialiser mechanism (`llvm.global_ctors` / a
#      `global_ctors` array) is emitted. Such a constructor runs
#      BEFORE `main`'s prologue; if it ever reached a `hash_key` it
#      would hash against key=0. Introducing one demands an explicit
#      seed re-init hook before this guard may be relaxed.

set -euo pipefail

ROOT="${1:-$(pwd)}"
CODEGEN="${ROOT}/crates/3-codegen/axle_codegen/src"

if [[ ! -d "$CODEGEN" ]]; then
    echo "OK: ${CODEGEN} does not exist (nothing to check)."
    exit 0
fi

fail=0

# Check 1: the prologue still seeds the key.
PROLOGUE="${CODEGEN}/hir_codegen/functions/emit_body.rs"
if ! grep -q 'emit_hash_seed_init' "$PROLOGUE"; then
    echo "[FORBIDDEN — hash seed init dropped from main prologue] ${PROLOGUE#"$ROOT/"}"
    echo "  Every hash_key would read key=0 (predictable, HashDoS-vulnerable)."
    fail=1
fi

# Check 2: no static-initialiser path that runs before main's prologue.
ctors=$(grep -rnE 'global_ctors|llvm\.global_ctors' "$CODEGEN" \
    --include='*.rs' || true)
if [[ -n "$ctors" ]]; then
    echo "[FORBIDDEN — static initialiser emitted; runs before the hash seed is set]"
    echo "$ctors" | sed "s#${ROOT}/#  #"
    echo "  A pre-main constructor can reach hash_key before @axle_hash_seed_lo/_hi"
    echo "  is written. Add an explicit seed re-init hook before relaxing this guard."
    fail=1
fi

if (( fail == 1 )); then
    exit 1
fi

echo "OK: hash seed is written in main's prologue before any hash_key use."
