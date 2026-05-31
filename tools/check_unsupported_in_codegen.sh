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
#   * Definitions in `crates/axle_codegen/src/error/` (the type itself,
#     the `unsupported(...)` helper)
#   * `#[cfg(test)]` modules and `tests/` directories

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/axle_codegen/src"

# Bump only with deliberate review — every new entry is technical debt.
BASELINE_COUNT=13

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

PATTERN='Err\(unsupported\(|CodegenError::Unsupported[[:space:]]*\{'

count=0
if [[ -d "$TARGET_DIR" ]]; then
    while IFS= read -r file; do
        # Skip the error-module definitions themselves.
        case "$file" in
            */error/*) continue ;;
        esac
        line_hits=$(grep -nE "$PATTERN" "$file" || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        test_start=$(test_boundary_line "$file")

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            if (( line_no < test_start )); then
                echo "[unsupported] ${file}:${line_no}: ${hit#*:}" >> "$HITS"
                count=$((count + 1))
            fi
        done <<< "$line_hits"
    done < <(find "$TARGET_DIR" -name '*.rs' -type f)
fi

echo "Current unsupported() sites: ${count} (baseline ${BASELINE_COUNT})"
if (( count > BASELINE_COUNT )); then
    echo
    cat "$HITS"
    echo
    echo "New unsupported-feature sites detected. Sema should reject"
    echo "the feature with a typed E0xxx diagnostic (see"
    echo "crates/axle_sema/src/hir_builder/checks/unsupported_features.rs)."
    echo "If a new transitional site is intentional, bump BASELINE_COUNT"
    echo "and document why in the commit message."
    exit 1
fi

echo "OK: unsupported() count within baseline."
