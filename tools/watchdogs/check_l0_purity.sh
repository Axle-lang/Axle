#!/usr/bin/env bash
# R-09 — L0 kernel purity.
#
# The L0 kernel crates (`axle_interval`, `axle_sema_kernel`, `axle_codegen_kernel`,
# `axle_codegen_llvm_kernel`) are language-agnostic mechanism: an interval
# algebra, a pass scheduler, a fixpoint engine, an LLVM IR builder. They must never reference the HIR, the AST, or any
# Axle policy type — the whole point of extracting them is that the
# mechanic is reusable and testable in isolation from Axle's semantics.
#
# This gate greps their sources for forbidden references. `inkwell` is
# allowed (the IR builder needs it); Axle domain types are not.
#
# Behaviour: any hit → print it, exit 1. No hits → "OK", exit 0.

set -euo pipefail

ROOT="${1:-$(pwd)}"
CRATES_DIR="${ROOT}/crates"

# The L0 kernel crates whose sources must stay Axle-agnostic.
L0_CRATES=(
    axle_interval
    axle_sema_kernel
    axle_codegen_kernel
    axle_codegen_llvm_kernel
)

# Forbidden identifiers: the Axle domain crates and their signature types.
# A kernel crate that names any of these has leaked policy into mechanism.
#
# `Hir[A-Za-z]*` rather than a list of exact names, and no closing `\b`. The
# earlier pattern anchored both ends of every name, so `\bHirExpr\b` did NOT
# match `HirExprKind` — `K` is a word character. Across sema and codegen the
# uncaught spellings are the DOMINANT ones (`HirExprKind` 5886 against
# `HirExpr` 3823; `HirStmtKind` 3088 against `HirStmt` 1968), and
# `HirFunction`, `HirBlock` and `HirLocal` were not listed at all. The gate was
# proving R-09 over the one name whose bare form happened to fire.
#
# `axle_codegen` joins the crate list because the manifest check below already
# refuses it, and the two halves disagreeing about what R-09 forbids is drift
# of its own.
FORBIDDEN_CRATES='axle_(hir|ast|sema|parser|lexer|codegen|runtime|stdlib|project|cli|lsp)'
FORBIDDEN='axle_hir|axle_ast|axle_sema|axle_parser|axle_lexer|axle_codegen|Hir[A-Za-z]*|AxleType'

EXIT=0
MATCHED_CRATES=0

for crate in "${L0_CRATES[@]}"; do
    # Resolve by search, not fixed depth: kernels live under a subsystem dir
    # (`crates/<N-layer>/<crate>/`), so a flat `crates/<crate>/src` path misses
    # them and the gate no-ops to green (the reorg drift the tripwire catches).
    manifest=$(find "$CRATES_DIR" -maxdepth 3 -type f -path "*/${crate}/Cargo.toml" | head -n1)
    # A kernel the gate lists but cannot find is a kernel it did not check:
    # skipping it would let a rename turn the gate green over half of R-09.
    if [[ -z "$manifest" ]]; then
        echo "[L0 PURITY] ${crate} was not found under crates/ — the gate cannot check it"
        EXIT=1
        continue
    fi
    src="$(dirname "$manifest")/src"
    if [[ ! -d "$src" ]]; then
        echo "[L0 PURITY] ${crate} has no src/ beside its Cargo.toml — the gate cannot check it"
        EXIT=1
        continue
    fi
    MATCHED_CRATES=$((MATCHED_CRATES + 1))

    # Cargo.toml dependency check: only axle_common (+ inkwell for the
    # LLVM kernel) may appear.
    #
    # EVERY dependency table, and the table-header spelling too. Cargo writes
    # the same edge four ways — `[dependencies]`, `[dev-dependencies]`,
    # `[build-dependencies]` and `[target.'cfg(windows)'.dependencies]` — and
    # it also accepts `[dependencies.axle_hir]`, where the crate is the table's
    # NAME and never starts a line inside it. A window opened only on
    # `^[dependencies]` reads all of those as absent, and the platform-table
    # form is exactly how this repository introduces OS-specific code (see
    # check_platform_cross.sh).
    if [[ -f "$manifest" ]]; then
        bad_dep=$(awk -v crates="$FORBIDDEN_CRATES" '
            /^[[:space:]]*\[/ {
                in_deps = ($0 ~ /dependencies\][[:space:]]*$/)
                if ($0 ~ ("dependencies\\." crates "\\]")) {
                    print
                    in_deps = 0
                }
                next
            }
            in_deps && $0 ~ ("^[[:space:]]*" crates "[[:space:]]*=") { print }
        ' "$manifest" || true)
        if [[ -n "$bad_dep" ]]; then
            echo "[L0 PURITY] ${crate}/Cargo.toml depends on a non-L0/L1 crate:"
            echo "$bad_dep"
            EXIT=1
        fi
    fi

    # `axle_common` is an allowed edge, but not all of it. The kernels read its
    # MECHANISM — `IntKind` / `IntBits` / `strength_reduce`, the vocabulary of a
    # machine integer; `word`, a machine word's width and byte order;
    # `span_width`, the width a span is formed in; and `edit_distance`, the
    # metric a "did you mean" hint ranks names by — none of which names a
    # language. Three of its modules are POLICY: `limits` states
    # where a field of an *Axle* object lives (an array's `[cap|len]` prefix, a
    # `Shared<T>`'s refcount header, a string's tagged length), `abi` names the
    # symbols of Axle's runtime, and `word_access` names the word intrinsics a
    # program calls. A kernel that reads any of them is a kernel a back end for
    # another language cannot reuse, which is the whole of R-09.
    #
    # This half is why the type scan above is not enough: it looks for Axle
    # type NAMES, and `ARRAY_CAP_OFFSET` is not one. The layout constants
    # crossed the boundary for the life of the repository with the gate green.
    for f in $(grep -rlE "axle_common::(limits|abi|word_access)\b" "$src" || true); do
        policy_hits=$(grep -nE "axle_common::(limits|abi|word_access)\b" "$f" | grep -vE '^[0-9]+:[[:space:]]*//' || true)
        if [[ -n "$policy_hits" ]]; then
            echo "[L0 PURITY] ${crate}/src reads Axle policy out of axle_common (R-09) in ${f}:"
            echo "$policy_hits"
            echo "  (the mechanism half — IntKind / IntBits / strength_reduce / word / span_width / edit_distance — is the allowed edge)"
            EXIT=1
        fi
    done

    # Source reference check — code only. Doc/line comments may name the
    # consumer crate in prose (e.g. "the mechanism `axle_sema` builds on"),
    # which is documentation, not a dependency; comment-only lines are
    # stripped before the scan. The Cargo.toml gate above is the hard
    # dependency check.
    for f in $(grep -rlE "\b(${FORBIDDEN})\b" "$src" || true); do
        code_hits=$(grep -nE "\b(${FORBIDDEN})\b" "$f" | grep -vE '^[0-9]+:[[:space:]]*//' || true)
        if [[ -n "$code_hits" ]]; then
            echo "[L0 PURITY] ${crate}/src references an Axle domain type (R-09) in ${f}:"
            echo "$code_hits"
            EXIT=1
        fi
    done
done

# The mechanism half must be mechanism all the way down. A kernel reading
# `edit_distance` reads whatever `edit_distance` imports, so a policy module
# reached from one of these crosses the boundary the scan above guards one hop
# further out, where a grep of the kernel's own sources cannot see it.
MECHANISM_MODULES=(int_kind strength_reduce word span_width edit_distance)
common_manifest=$(find "$CRATES_DIR" -maxdepth 3 -type f -path "*/axle_common/Cargo.toml" | head -n1)
if [[ -n "$common_manifest" ]]; then
    common_src="$(dirname "$common_manifest")/src"
    for module in "${MECHANISM_MODULES[@]}"; do
        for f in "${common_src}/${module}.rs" "${common_src}/${module}"; do
            [[ -e "$f" ]] || continue
            policy_hits=$(grep -rnE "(crate|axle_common)::(limits|abi|word_access)\b" "$f" | grep -vE ':[0-9]+:[[:space:]]*//|^[0-9]+:[[:space:]]*//' || true)
            if [[ -n "$policy_hits" ]]; then
                echo "[L0 PURITY] axle_common's mechanism module \`${module}\` reads Axle policy (R-09) — every kernel reading it inherits the edge:"
                echo "$policy_hits"
                EXIT=1
            fi
        done
    done
fi

# Tripwire: if neither kernel resolved, the gate scanned nothing and its green
# certifies R-09 over zero crates. Fail loudly on such a path drift.
if (( MATCHED_CRATES == 0 )); then
    echo "FAIL: L0-purity gate matched no kernel crates — crate-path drift (expected crates/<layer>/<kernel>/src)."
    exit 1
fi

if (( EXIT == 0 )); then
    echo "OK: L0 kernel crates reference no Axle domain type and read no Axle policy (R-09) (${MATCHED_CRATES} kernels checked)."
fi

exit "$EXIT"
