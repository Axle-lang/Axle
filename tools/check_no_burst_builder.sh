#!/usr/bin/env bash
# Reject a raw inkwell `Builder` use in codegen production — the whole
# `cg.mcg.builder` surface, save the one `unsafe` GEP.
#
# Every IR op has a guarded wrapper on the kernel's `FnBuilder` (`cg.ir()`):
# terminators (`br`/`cond_br`/`ret`/`switch`, behind `require_open_block`), φ
# (`phi` / `phi_seal`, non-empty + type-checked), the arithmetic / bitwise /
# shift / cast ops (generic over inkwell's `IntMathValue` / `FloatMathValue`,
# so one wrapper serves scalar and SIMD), the SIMD compares / element ops
# (`vector.rs`), `store` / `load` / `call` / `memcpy` / `memset` / `alloca_in_entry`
# and the safe `struct_gep`. Reaching `cg.mcg.builder` directly bypasses those
# guards, so it is forbidden.
#
# The ONE exception is the general-pointer GEP: inkwell marks
# `build_in_bounds_gep` / `build_gep` `unsafe`, which the kernel
# `#![forbid(unsafe_code)]`s, so it is written inline as
# `cg.mcg.builder.build_in_bounds_gep(…)` behind a `// SAFETY:` note in
# codegen. (The safe field GEP `struct_gep` lives on `cg.ir()`.)
#
# This gate forbids both `&cg.mcg.builder` (a burst binding or a builder handed
# to a helper) and inline `cg.mcg.builder.build_*`, except the two GEP builders.
#
# Tolerated: `tests/` dirs, `tests.rs` / `*_tests.rs`, `src/tests/`, inline test
# modules (via tools/lib/test_boundary.sh), comment lines.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/axle_codegen/src"

hits=$(scan_production_hits '&cg\.mcg\.builder|cg\.mcg\.builder\.build_' "${TARGET}" \
    | grep -vE ':[0-9]+:[[:space:]]*//' \
    | grep -vE 'build_in_bounds_gep|build_gep' || true)

if [[ -n "$hits" ]]; then
    echo "raw 'cg.mcg.builder' use found in codegen production:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Route every op through the guarded builder 'cg.ir()' — terminators"
    echo "(br/cond_br/ret/switch), φ via 'phi_seal', arithmetic / casts / vector"
    echo "ops / store / load / call. The only raw builder use is the unsafe"
    echo "'cg.mcg.builder.build_in_bounds_gep(…)' GEP (inkwell marks it unsafe)."
    exit 1
fi

echo "OK: no raw 'cg.mcg.builder' use in codegen production (outside the unsafe GEP)."
