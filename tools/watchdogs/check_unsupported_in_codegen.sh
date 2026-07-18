#!/usr/bin/env bash
# Cap the count of `CodegenError::Unsupported` sites in axle_codegen.
#
# Every site is a feature sema should reject upstream with a typed
# E0xxx diagnostic. `Unsupported` is a transitional whitelist: the
# baseline is the current HEAD count; the script fails when the count
# grows so new code doesn't sneak in another unsupported-feature path.
#
# To intentionally bump the baseline (e.g. after legitimately adding
# a new transitional site), update `BASELINE_COUNT` below and the
# matching note in the commit message.
#
# Sites we count:
#   * `Err(unsupported(...))` calls
#   * `CodegenError::Unsupported { ... }` struct literals
#
# Tolerated:
#   * Definitions in `crates/3-codegen/axle_codegen/src/error/` (the type itself,
#     the `unsupported(...)` helper)
#   * `#[cfg(test)]` modules and `tests/` directories

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/3-codegen/axle_codegen/src"

# Bump only with deliberate review — every new entry is technical debt.
BASELINE_COUNT=13

PATTERN='Err\(unsupported\(|CodegenError::Unsupported[[:space:]]*\{'

# Hits minus the error-module definitions, filtered to production by the
# inline test-module boundary only. Unlike `scan_production_hits`, this
# deliberately does NOT drop `tests.rs` / `src/tests/` FILES — the original
# scanner counted their sites too (only inline `#[cfg(test)]` blocks were
# excluded via the boundary), so preserving the count means matching that.
hits=$(
    grep -rnE --include='*.rs' -- "$PATTERN" "$TARGET_DIR" 2>/dev/null \
        | grep -vE '/error/' \
        | {
            last_file="" last_boundary=0
            while IFS= read -r hit; do
                file=${hit%%:*}
                after=${hit#*:}
                line=${after%%:*}
                content=${after#*:}
                if [[ "$file" != "$last_file" ]]; then
                    last_boundary=$(test_boundary_line "$file")
                    last_file=$file
                fi
                ((line < last_boundary)) && printf '%s:%s:%s\n' "$file" "$line" "$content"
            done
        } || true
)
if [[ -z "$hits" ]]; then
    count=0
else
    count=$(printf '%s\n' "$hits" | grep -c '^')
fi

echo "Current unsupported() sites: ${count} (baseline ${BASELINE_COUNT})"
if ((count > BASELINE_COUNT)); then
    echo
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[unsupported] \1: /'
    echo
    echo "New unsupported-feature sites detected. Sema should reject"
    echo "the feature with a typed E0xxx diagnostic (see"
    echo "crates/2-sema/axle_sema/src/hir_builder/checks/unsupported_features.rs)."
    echo "If a new transitional site is intentional, bump BASELINE_COUNT"
    echo "and document why in the commit message."
    exit 1
fi

echo "OK: unsupported() count within baseline."
