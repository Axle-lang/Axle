#!/usr/bin/env bash
# Reject `format!("{:?}", *_ty)` patterns in user-facing diagnostics.
#
# CONV-009: type rendering for diagnostics goes through
# `axle_sema::pretty::pretty_type` so users see `Point*` instead of
# `HeapOwned(User(TypeId(3)))`. The grep below blocks any use of
# `format!("{:?}", *_ty)` in the sema and codegen crates outside test
# code.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/3-codegen/axle_codegen/src"
    "${ROOT}/crates/2-sema/axle_sema/src"
)

hits=$(scan_production_hits 'format!\("\{:\?\}".*\.(ty|return_type|expected|found)' "${TARGETS[@]}" || true)

if [[ -n "$hits" ]]; then
    echo "{:?}-formatted types found in user-facing diagnostics:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Use axle_sema::pretty::pretty_type(types, ty) instead — see"
    echo "crates/2-sema/axle_sema/src/pretty.rs."
    exit 1
fi

echo "OK: no {:?}-formatted types in diagnostics under ${TARGETS[*]}."
