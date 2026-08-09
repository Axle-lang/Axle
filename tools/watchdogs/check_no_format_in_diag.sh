#!/usr/bin/env bash
# Reject an inline `format!(...)` message body at a
# diagnostic-construction site in sema and codegen.
#
# Every user-facing diagnostic message lives in a typed factory under
# `crates/3-codegen/axle_codegen/src/error/msg/*.rs` or
# `crates/2-sema/axle_sema/src/error/msg/*.rs`. Producing a `format!(...)`
# string inline at the call site bypasses the factory: a future
# wording change has to chase every duplicate.
#
# Two shapes count as an inline message body, and a message that fits
# on one line is no less inline than one rustfmt had to wrap:
#   1. multi-line — `format!(` whose opening line carries no closing
#      `)`, so the body spills over several lines;
#   2. single-line prose — `format!("… …", …)` closed on its own line
#      whose format string contains a space, i.e. it spells a sentence
#      rather than plumbing a value.
#
# The space is what separates a message from a fragment: a bare
# `format!("{}", x.0)` / `format!("{prefix}{id}")` stringifies one value
# and stays tolerated — it carries no wording to centralise.
#
# Skip:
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
        # Shape 1: `format!(` on a line with no closing ')' — the body
        # spills over the following lines.
        # Shape 2: a `format!("… …", …)` that opens and closes on one
        # line and whose format string carries a space (prose, not a
        # `format!("{}", x)` value fragment).
        line_hits=$( { grep -nE 'format!\(' "$file" | grep -vE 'format!\([^)]*\)'
                       grep -nE 'format!\("[^"]*[[:space:]][^"]*"[^)]*\)' "$file"
                     } | sort -t: -k1,1n -u || true)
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
    echo "Inline format!() message body at diagnostic sites:"
    cat "$HITS"
    echo
    echo "Move the message body to a factory in error/msg/* and call"
    echo "it from the site (e.g. msg::diamond_branch_without_exit())."
    exit 1
fi

echo "OK: no inline format!() message body at diag sites in ${TARGETS[*]}."
