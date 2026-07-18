#!/usr/bin/env bash
# Reject `Span::dummy()` outside test code.
#
# CONV-024: `Span::dummy()` is a shim reserved for the test harness;
# production code in `axle_codegen` and `axle_sema` must use a typed
# variant of `Span` (`Source` / `Inherited` / `RuntimeSynth`) instead.
#
# Tolerated locations:
#   * `#[cfg(test)]` modules
#   * functions named `fn test_*`
#   * top-level `tests/` directories
#   * `axle_diagnostics` itself (definition + back-compat shim)
#   * `axle_common::span` re-export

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

hits=$(scan_production_hits 'Span::dummy\(\)' "${TARGETS[@]}" || true)

if [[ -n "$hits" ]]; then
    echo "Span::dummy() found outside #[cfg(test)] in production code:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Use Span::Source(SourceSpan::new(...)) for real spans, or"
    echo "Span::RuntimeSynth { function } when synthesising codegen-only nodes."
    exit 1
fi

echo "OK: no Span::dummy() in production code under ${TARGETS[*]}."
