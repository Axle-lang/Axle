#!/usr/bin/env bash
# Reject multi-line `format!(...)` calls at diagnostic-construction
# sites in sema and codegen.
#
# Every user-facing diagnostic message lives in a typed factory under
# `crates/3-codegen/axle_codegen/src/error/msg/*.rs` or
# `crates/2-sema/axle_sema/src/error/msg/*.rs`. Producing a `format!(...)`
# string inline at the call site bypasses the factory: a future
# wording change has to chase every duplicate. Single-line `format!`
# wrappers around a tiny fragment (`format!("{}", x.0)`) stay
# tolerated; the multi-line case is what flags an ad-hoc diagnostic
# body.
#
# Heuristic: detect `format!(` whose opening line does not close with
# `)` on the same line — that's the multi-line shape. Skip:
#   * `#[cfg(test)]` modules / `tests/` directories
#   * the `error/msg/` modules themselves (they ARE the factories)
#   * doc-comments and `//` comments

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/3-codegen/axle_codegen/src"
    "${ROOT}/crates/2-sema/axle_sema/src"
)

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0

for dir in "${TARGETS[@]}"; do
    if [[ ! -d "$dir" ]]; then continue; fi
    while IFS= read -r file; do
        # Skip the centralised message-factory modules.
        case "$file" in
            */error/msg/*|*/error/mod.rs) continue ;;
        esac
        # `format!(` on a line, where the same line has no closing
        # ')'. We grep for the open without a same-line close.
        line_hits=$(grep -nE 'format!\(' "$file" | grep -vE 'format!\([^)]*\)' || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        test_start=$(test_boundary_line "$file")

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            line_body=$(echo "$hit" | cut -d: -f2-)
            case "$(echo "$line_body" | sed 's/^[[:space:]]*//')" in
                '//'*|'///'*|'//!'*) continue ;;
            esac
            if (( line_no >= test_start )); then continue; fi
            # Only flag format!(...) calls that look like diagnostic
            # construction. Heuristic: the call is the argument of
            # `internal_err(`, `unsupported(`, `.message(`, or appears
            # as part of an `Err(...)`. Walk a 4-line lookback.
            start=$(( line_no > 4 ? line_no - 4 : 1 ))
            ctx=$(sed -n "${start},${line_no}p" "$file")
            if echo "$ctx" | grep -qE 'internal_err\(|unsupported\(|\.message\(|Err\('; then
                echo "[FORBIDDEN] ${file}:${line_no}: ${line_body}" >> "$HITS"
                found_any=1
            fi
        done <<< "$line_hits"
    done < <(find "$dir" -name '*.rs' -type f)
done

if (( found_any == 1 )); then
    echo "Multi-line format!() at diagnostic sites:"
    cat "$HITS"
    echo
    echo "Move the message body to a factory in error/msg/* and call"
    echo "it from the site (e.g. msg::diamond_branch_without_exit())."
    exit 1
fi

echo "OK: no multi-line format!() at diag sites in ${TARGETS[*]}."
