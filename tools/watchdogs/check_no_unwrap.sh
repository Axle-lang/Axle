#!/usr/bin/env bash
# Reject `.unwrap()` in compiler production code.
#
# `.unwrap()` on a `Result` / `Option` is a silent panic site with no
# documented invariant. CONV-021 requires `.unwrap()` to be replaced
# by either:
#   - the `?` operator (propagation),
#   - `.unwrap_or(...)` / `.unwrap_or_else(...)` / `.unwrap_or_default()`,
#   - `.expect("<reason>")` (which embeds the invariant in the panic
#     message — `.expect` is tolerated by this check because the
#     string IS the justification).
#
# Tolerated locations:
#   * `tests/` directories (per-crate integration tests).
#   * `tests.rs` / `*_tests.rs` files included via `#[cfg(test)]`.
#   * `src/tests/` subdirectories (inline test modules organised as a
#     sub-module rather than inline `#[cfg(test)]`).
#   * Lines inside an inline `#[cfg(test)] mod tests { … }` (detected
#     by the first `#[cfg(test)]` annotation in the file).
#   * Comment lines (doc strings naming `.unwrap()` as anti-pattern).
#
# Same shape as `tools/check_no_typeid_zero.sh`.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/0-base/axle_common/src"
    "${ROOT}/crates/0-base/axle_diagnostics/src"
    "${ROOT}/crates/0-base/axle_ast/src"
    "${ROOT}/crates/0-base/axle_hir/src"
    "${ROOT}/crates/1-frontend/axle_lexer/src"
    "${ROOT}/crates/1-frontend/axle_parser/src"
    "${ROOT}/crates/2-sema/axle_sema/src"
    "${ROOT}/crates/3-codegen/axle_codegen/src"
    "${ROOT}/crates/6-tools/axle_cli/src"
    "${ROOT}/crates/6-tools/axle_lsp/src"
    "${ROOT}/crates/6-tools/axle_mcp/src"
)

# Match `.unwrap()` only (`.unwrap_or*` variants are allowed); drop pure
# comment lines. One tree walk; the test-module boundary is probed only for
# the files actually flagged.
hits=$(scan_production_hits '\.unwrap\(\)' "${TARGETS[@]}" | grep -vE ':[0-9]+:[[:space:]]*//' || true)

if [[ -n "$hits" ]]; then
    echo ".unwrap() found in production code (outside #[cfg(test)] / tests/):"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Replace with one of:"
    echo "  * '?' — propagate the error to the caller"
    echo "  * '.unwrap_or(...)' / '.unwrap_or_else(...)' / '.unwrap_or_default()'"
    echo "  * '.expect(\"<invariant reason>\")' — document why the panic is unreachable"
    echo
    echo "See CONV-021 / CONV-022."
    exit 1
fi

echo "OK: no .unwrap() in production code under the audited crates."
