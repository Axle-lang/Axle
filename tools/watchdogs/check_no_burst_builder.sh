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
# The scan is chain-aware, and has to be: rustfmt splits a long method chain
# across lines, so `cg.mcg.builder.build_extract_value(…)` reaches the file as
#
#     cg.mcg
#         .builder
#         .build_extract_value(…)
#
# and a line-oriented grep for the dotted path matches none of the three. That
# blind spot is not hypothetical — it is how `build_extract_value` /
# `build_int_compare` / `build_int_add` calls survived this gate. So a line
# whose trimmed form *ends* at `.builder` opens a pending chain, and the next
# `.build_*` line is judged against the GEP exception exactly as an inline one.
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
TARGET="${ROOT}/crates/3-codegen/axle_codegen/src"

# Inline form: the whole chain on one line.
inline_hits=$(scan_production_hits '&cg\.mcg\.builder|cg\.mcg\.builder\.build_' "${TARGET}" \
    | grep -vE ':[0-9]+:[[:space:]]*//' \
    | grep -vE 'build_in_bounds_gep|build_gep' || true)

# Split form: rustfmt broke the chain. Walk each production file, remember a
# line that trails off at `.builder`, and judge the `.build_*` that follows it.
# The reported line is the `.build_*` call, which is what a reader needs.
#
# One awk over the whole list: the walk is a two-state machine over lines, so
# the only reason to start a process is the list, not the file.
mapfile -t FILES < <(
    find "${TARGET}" -name '*.rs' -type f \
        -not -path '*/tests/*' -not -name 'tests.rs' -not -name '*_tests.rs' \
        2>/dev/null | sort
)

split_hits=""
if ((${#FILES[@]} > 0)); then
    REGIONS=$(mktemp)
    trap 'rm -f "$REGIONS"' EXIT
    test_regions_bulk "${FILES[@]}" >"$REGIONS"
    split_hits=$(printf '%s\0' "${FILES[@]}" | xargs -0 awk -v regfile="$REGIONS" \
        "$BOUNDARY_PROLOGUE"'
        FNR == 1 { pending = 0 }
        {
            line = $0
            sub(/^[[:space:]]+/, "", line)
            sub(/[[:space:]]+$/, "", line)
            if (line ~ /^\/\//) { next }
            if (pending && line ~ /^\.build_/) {
                if (line !~ /^\.build_(in_bounds_)?gep[[:space:]]*\(/) {
                    printf "%s:%d:%s\n", FILENAME, FNR, line
                }
                pending = 0
                next
            }
            pending = (line ~ /\.builder$/)
        }
    ' || true)
fi

hits=$(printf '%s\n%s' "$inline_hits" "$split_hits" | grep -vE '^[[:space:]]*$' || true)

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
