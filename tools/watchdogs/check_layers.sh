#!/usr/bin/env bash
# Verify the L0-L4 architectural layering rules (R-01 … R-09, see
# .claude/docs/overview/crate-layout.md and CONV §0/§1).
#
# The script only inspects `[dependencies]` blocks — `[dev-dependencies]`
# are allowed to reach across layers (tests in axle_codegen pulling in
# axle_parser+axle_sema is fine).
#
# Behaviour:
#   * New violations (any rule whose hit isn't on `KNOWN_VIOLATIONS`) →
#     exit 1.
#   * Allowlisted violations → printed with a WARN prefix, exit 0.
#   * No violations at all → "OK", exit 0.

set -euo pipefail

ROOT="${1:-$(pwd)}"
CRATES_DIR="${ROOT}/crates"

# Format: "<crate> <forbidden_dep> <reason>"
RULES=(
    "axle_ast            axle_lexer       L1 cannot depend on L2"
    "axle_ast            axle_parser      L1 cannot depend on L2"
    "axle_ast            axle_sema        L1 cannot depend on L2"
    "axle_ast            axle_codegen     L1 cannot depend on L3"
    "axle_ast            axle_runtime     L1 cannot depend on L3"
    "axle_ast            axle_stdlib      L1 cannot depend on L3"
    "axle_hir            axle_lexer       L1 cannot depend on L2"
    "axle_hir            axle_parser      L1 cannot depend on L2"
    "axle_hir            axle_sema        L1 cannot depend on L2"
    "axle_hir            axle_codegen     L1 cannot depend on L3"
    "axle_hir            axle_runtime     L1 cannot depend on L3"
    "axle_hir            axle_stdlib      L1 cannot depend on L3"
    "axle_diagnostics    axle_ast         L1 must not depend on AST shape"
    "axle_diagnostics    axle_hir         L1 must not depend on HIR shape"
    "axle_diagnostics    axle_lexer       L1 cannot depend on L2"
    "axle_diagnostics    axle_parser      L1 cannot depend on L2"
    "axle_diagnostics    axle_sema        L1 cannot depend on L2"
    "axle_diagnostics    axle_codegen     L1 cannot depend on L3"
    "axle_codegen        axle_ast         CODEGEN must read HIR only"
    "axle_codegen        axle_lexer       CODEGEN must read HIR only"
    "axle_codegen        axle_parser      CODEGEN must read HIR only"
    "axle_codegen        axle_sema        CODEGEN must not import sema"
    "axle_codegen        axle_cli         L3 cannot depend on L4"
    "axle_codegen        axle_lsp         L3 cannot depend on L4"
    "axle_project        axle_sema        Project resolution stops at the parser (no sema)"
    "axle_project        axle_codegen     Project resolution must not depend on codegen"
    "axle_project        axle_runtime     Project resolution must not depend on the runtime"
    "axle_project        axle_cli         L3 cannot depend on L4"
    "axle_project        axle_lsp         L3 cannot depend on L4"
    "axle_sema_kernel    axle_hir         L0 kernel must not depend on the HIR (R-09)"
    "axle_sema_kernel    axle_ast         L0 kernel must not depend on the AST (R-09)"
    "axle_sema_kernel    axle_sema        L0 kernel sits below sema (R-09)"
    "axle_sema_kernel    axle_diagnostics L0 kernel depends only on axle_common (R-09)"
    "axle_codegen_kernel axle_hir         L0 kernel must not depend on the HIR (R-09)"
    "axle_codegen_kernel axle_ast         L0 kernel must not depend on the AST (R-09)"
    "axle_codegen_kernel axle_sema        L0 kernel sits below sema (R-09)"
    "axle_codegen_kernel axle_codegen     L0 kernel sits below codegen (R-09)"
    "axle_runtime        axle_sema        Runtime cannot depend on sema"
    "axle_runtime        axle_codegen     Runtime cannot depend on codegen"
    "axle_runtime        axle_cli         L3 cannot depend on L4"
    "axle_runtime        axle_lsp         L3 cannot depend on L4"
)

# Allowlisted cross-layer dependencies, each "<crate>:<forbidden>".
# Empty: every crate currently honours R-01 … R-08. An entry here
# downgrades one rule hit to a warning and must carry a justification.
KNOWN_VIOLATIONS=()

# Extract the [dependencies] block of a Cargo.toml — strips
# [dev-dependencies], [build-dependencies], etc.
deps_block() {
    awk '
        /^\[dependencies\]/        { p=1; next }
        /^\[/                       { p=0 }
        p                            { print }
    ' "$1"
}

is_known() {
    local key="$1"
    for k in "${KNOWN_VIOLATIONS[@]}"; do
        if [[ "$k" == "$key" ]]; then return 0; fi
    done
    return 1
}

EXIT=0
WARN_COUNT=0
NEW_COUNT=0
MATCHED_CRATES=0

for rule in "${RULES[@]}"; do
    crate=$(echo "$rule" | awk '{print $1}')
    forbidden=$(echo "$rule" | awk '{print $2}')
    reason=$(echo "$rule" | awk '{$1=""; $2=""; print}' | sed 's/^[[:space:]]*//')

    # Resolve the manifest by search, not by fixed depth: crates live under a
    # subsystem dir (`crates/<N-layer>/<crate>/Cargo.toml`), so a flat
    # `crates/<crate>/Cargo.toml` path silently misses every crate and the gate
    # no-ops to green (the reorg drift this tripwire guards against).
    cargo_toml=$(find "$CRATES_DIR" -maxdepth 3 -type f -path "*/${crate}/Cargo.toml" | head -n1)
    if [[ -z "$cargo_toml" || ! -f "$cargo_toml" ]]; then continue; fi
    MATCHED_CRATES=$((MATCHED_CRATES + 1))

    block=$(deps_block "$cargo_toml")
    if [[ -z "$block" ]]; then continue; fi

    if echo "$block" | grep -qE "^[[:space:]]*${forbidden}[[:space:]]*=" \
       || echo "$block" | grep -qE "path[[:space:]]*=[[:space:]]*\"[^\"]*${forbidden}\""; then
        key="${crate}:${forbidden}"
        if is_known "$key"; then
            echo "[WARN — allowlisted violation] ${crate} -> ${forbidden}"
            echo "                                ${reason}"
            WARN_COUNT=$((WARN_COUNT + 1))
        else
            echo "[LAYER VIOLATION] ${crate} -> ${forbidden}"
            echo "                  ${reason}"
            NEW_COUNT=$((NEW_COUNT + 1))
            EXIT=1
        fi
    fi
done

# Tripwire: if not a single rule's crate manifest resolved, the gate scanned
# nothing and its green is meaningless (a path drift like the crate reorg).
# Fail loudly rather than certify layering over zero crates.
if (( MATCHED_CRATES == 0 )); then
    echo "FAIL: layering gate matched no crates — crate-path drift (expected manifests under crates/<layer>/<crate>/)."
    exit 1
fi

if (( EXIT == 0 )); then
    if (( WARN_COUNT == 0 )); then
        echo "OK: layer rules respected across crates/ (${MATCHED_CRATES} crates checked)."
    else
        echo "OK (with ${WARN_COUNT} allowlisted violation(s), ${MATCHED_CRATES} crates checked)."
    fi
fi

exit "$EXIT"
