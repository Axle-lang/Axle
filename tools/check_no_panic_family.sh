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

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/axle_common/src"
    "${ROOT}/crates/axle_diagnostics/src"
    "${ROOT}/crates/axle_ast/src"
    "${ROOT}/crates/axle_hir/src"
    "${ROOT}/crates/axle_lexer/src"
    "${ROOT}/crates/axle_parser/src"
    "${ROOT}/crates/axle_sema/src"
    "${ROOT}/crates/axle_codegen/src"
    "${ROOT}/crates/axle_cli/src"
    "${ROOT}/crates/axle_lsp/src"
)

# Panic-family macro invocations plus empty `.expect("")`.
PATTERN='\b(panic|unreachable|todo|unimplemented)!|\.expect\(""\)'

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0
for dir in "${TARGETS[@]}"; do
    if [[ ! -d "$dir" ]]; then continue; fi
    while IFS= read -r file; do
        base=$(basename "$file")
        if [[ "$base" == "tests.rs" || "$base" == *"_tests.rs" ]]; then
            continue
        fi
        if [[ "$file" == *"/src/tests/"* ]]; then
            continue
        fi

        line_hits=$(grep -nE "$PATTERN" "$file" | grep -vE '^[0-9]+:[[:space:]]*//' || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        test_start=$(test_boundary_line "$file")

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            if (( line_no < test_start )); then
                echo "[FORBIDDEN] ${file}:${line_no}: ${hit#*:}" >> "$HITS"
                found_any=1
            fi
        done <<< "$line_hits"
    done < <(find "$dir" -name '*.rs' -type f)
done

if (( found_any == 1 )); then
    echo "panic-family macro / empty .expect(\"\") found in production code:"
    cat "$HITS"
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
