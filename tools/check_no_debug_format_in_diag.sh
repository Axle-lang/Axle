#!/usr/bin/env bash
# Reject `format!("{:?}", *_ty)` patterns in user-facing diagnostics.
#
# Vague 1 of the rearchitecture (`AXLE_REARCHITECTURE.md` §2.6, F-15)
# moved type rendering for diagnostics to `axle_sema::pretty::pretty_type`
# so users see `Point*` instead of `HeapOwned(User(TypeId(3)))`. The grep
# below blocks any new use of `format!("{:?}", *_ty)` in the sema and
# codegen crates outside test code.

set -euo pipefail

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/axle_codegen/src"
    "${ROOT}/crates/axle_sema/src"
)

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0
PATTERN='format!\("\{:\?\}".*\.(ty|return_type|expected|found)'

for dir in "${TARGETS[@]}"; do
    if [[ ! -d "$dir" ]]; then continue; fi
    while IFS= read -r file; do
        line_hits=$(grep -nE "$PATTERN" "$file" || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        test_start=$(grep -nE '^[[:space:]]*#\[cfg\(test\)\]|^[[:space:]]*mod tests\b' "$file" | head -1 | cut -d: -f1)
        if [[ -z "$test_start" ]]; then test_start=999999; fi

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
    echo "{:?}-formatted types found in user-facing diagnostics:"
    cat "$HITS"
    echo
    echo "Use axle_sema::pretty::pretty_type(types, ty) instead — see"
    echo "crates/axle_sema/src/pretty.rs."
    exit 1
fi

echo "OK: no {:?}-formatted types in diagnostics under ${TARGETS[*]}."
