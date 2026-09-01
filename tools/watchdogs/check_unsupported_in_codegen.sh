#!/usr/bin/env bash
# Cap the count of `CodegenError::Unsupported` sites in axle_codegen.
#
# Every site is a feature sema should reject upstream with a typed
# E0xxx diagnostic. `Unsupported` is codegen deciding what the founding
# contract gives sema — a user who wrote the expression gets a codegen
# message where a spanned E0xxx belongs — so the count is a debt, and this
# gate is the ratchet that keeps it monotone.
#
# The ratchet turns **both ways**, and only the first half was here before.
# A count above the baseline fails: no new site sneaks in. A count *below*
# it fails too, naming the number to write: a baseline left above the real
# count is slack, and slack is room for a removed site to come back with
# nothing going red. It sat at 13 against 8 for exactly that reason.
#
# So a change that removes a site lowers `BASELINE_COUNT` in the same
# commit, and one that legitimately adds a site raises it there — either
# way the number is edited by whoever moved it, and the commit message
# says why.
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
BASELINE_COUNT=8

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
    echo "If a new transitional site is intentional, raise BASELINE_COUNT"
    echo "to ${count} and document why in the commit message."
    exit 1
fi

if ((count < BASELINE_COUNT)); then
    echo
    echo "The debt shrank and the ratchet did not follow: ${count} sites"
    echo "against a baseline of ${BASELINE_COUNT}. Set BASELINE_COUNT=${count}"
    echo "in this script, in the commit that removed the site — a baseline"
    echo "above the real count is room for a removed site to return with"
    echo "nothing going red."
    exit 1
fi

echo "OK: unsupported() count is exactly the baseline (${count})."
