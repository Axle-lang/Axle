#!/usr/bin/env bash
# Reject the panic family (`panic!` / `unreachable!` / `todo!` /
# `unimplemented!`) and empty `.expect("")` in compiler production code.
#
# A panic-family macro is a crash with no user-facing diagnostic — the
# unwind can even cross the FFI boundary. A case that "cannot happen" is
# modelled as a propagated internal error (`internal_err(msg::…)` in
# codegen, `SemanticError::*` in sema) or, when genuinely unreachable, as
# `.expect("<invariant>")` whose message IS the invariant. An empty
# `.expect("")` documents nothing and is treated as a violation.
#
# Tolerated locations:
#   * `tests/` directories and `tests.rs` / `*_tests.rs` files.
#   * `src/tests/` subdirectories.
#   * lines inside an inline test module (see tools/lib/test_boundary.sh).
#   * comment lines (doc strings naming the macros as anti-patterns).
#
# See CONV-022 / CONV-023. Same shape as tools/check_no_unwrap.sh.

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

# Panic-family macro invocations plus empty `.expect("")`.
hits=$(scan_production_hits '\b(panic|unreachable|todo|unimplemented)!|\.expect\(""\)' "${TARGETS[@]}" | grep -vE ':[0-9]+:[[:space:]]*//' || true)

if [[ -n "$hits" ]]; then
    echo "panic-family macro / empty .expect(\"\") found in production code:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Replace with one of:"
    echo "  * 'internal_err(msg::…)' (codegen) / 'SemanticError::*' (sema),"
    echo "    propagated as data — the case becomes a diagnostic, not a crash."
    echo "  * '.expect(\"<invariant reason>\")' when genuinely unreachable."
    echo
    echo "See CONV-022 / CONV-023."
    exit 1
fi

echo "OK: no panic-family macros in production code under the audited crates."
