#!/usr/bin/env bash
# Reject `.unwrap()` in compiler production code.
#
# `.unwrap()` on a `Result` / `Option` is a silent panic site with no
# documented invariant. The project's coding rules (`.claude/rules/core.md`
# §2.1, §2.3) require `.unwrap()` to be replaced by either:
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
        # Skip files under any `src/tests/` subdir.
        if [[ "$file" == *"/src/tests/"* ]]; then
            continue
        fi

        # Match `.unwrap()` only — `.unwrap_or*` variants are allowed.
        # Skip pure comment lines.
        line_hits=$(grep -nE '\.unwrap\(\)' "$file" | grep -vE '^[0-9]+:[[:space:]]*//' || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        # Inline `#[cfg(test)]` boundary — lines at/after the first
        # such attribute are test code.
        test_start=$(grep -nE '^[[:space:]]*#\[cfg\(test\)\]' "$file" | head -1 | cut -d: -f1 || true)
        if [[ -z "$test_start" ]]; then
            test_start=999999
        fi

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
    echo ".unwrap() found in production code (outside #[cfg(test)] / tests/):"
    cat "$HITS"
    echo
    echo "Replace with one of:"
    echo "  * '?' — propagate the error to the caller"
    echo "  * '.unwrap_or(...)' / '.unwrap_or_else(...)' / '.unwrap_or_default()'"
    echo "  * '.expect(\"<invariant reason>\")' — document why the panic is unreachable"
    echo
    echo "See .claude/rules/core.md §2.1 / §2.3."
    exit 1
fi

echo "OK: no .unwrap() in production code under the audited crates."
