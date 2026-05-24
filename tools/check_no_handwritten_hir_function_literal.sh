#!/usr/bin/env bash
# Forbid explicit repetition of the HirFunction analysis-phase default fields.
#
# `HirFunction` carries several fields populated by sema analysis passes
# (may_throw, uses_arena, ctor_inits_all, effective_return_type, inline_hint,
# fp_mode, link_name: None). Their `#[derive(Default)]` values are correct
# for every construction site that runs before those passes. Writing them
# out explicitly creates maintenance debt: if a new field is added the
# pattern must be updated in N places instead of one.
#
# Rule: any `HirFunction { … }` literal that explicitly sets one of the
# sentinel analysis-phase fields is a violation. Construction sites must
# use `..Default::default()` (or `..HirFunction::default()`) to absorb
# them. Fields that carry real per-site values (id, name, kind, params,
# return_type, body, throws, is_async, is_native, locals, span, link_name
# with a non-None value) are always fine.
#
# Checked fields (all have Default values that are correct pre-analysis):
#   fp_mode: axle_hir::FpMode::default()  /  fp_mode: FpMode::default()
#   may_throw: false
#   uses_arena: false
#   ctor_inits_all: false
#   effective_return_type: HirType::Unit  / axle_hir::HirType::Unit
#   inline_hint: axle_hir::InlineHint::default() / InlineHint::None / InlineHint::default()
#   link_name: None
#
# Test-only files (tests.rs, *_tests.rs, */tests/*) are skipped entirely —
# the rule is about production call sites.  Inline #[cfg(test)] blocks
# within production files are skipped by line-number comparison against
# the first test-module marker.

set -euo pipefail

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/axle_sema/src"
    "${ROOT}/crates/axle_codegen/src"
)

# Grep pattern — any of the sentinel fields written explicitly.
PATTERN='fp_mode:[[:space:]]*.*FpMode::default\(\)\|may_throw:[[:space:]]*false\|uses_arena:[[:space:]]*false\|ctor_inits_all:[[:space:]]*false\|effective_return_type:[[:space:]]*.*HirType::Unit\|inline_hint:[[:space:]]*.*InlineHint::\|link_name:[[:space:]]*None'

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0

for dir in "${TARGETS[@]}"; do
    if [[ ! -d "$dir" ]]; then continue; fi
    while IFS= read -r file; do
        base=$(basename "$file")
        # Whole-file skips: dedicated test files.
        case "$base" in
            tests.rs|*_tests.rs) continue ;;
        esac
        case "$file" in
            */tests/*) continue ;;
        esac

        line_hits=$(grep -nE "$PATTERN" "$file" || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        # Determine where inline test module begins.
        test_start=$(grep -nE '^[[:space:]]*#\[cfg\(test\)\]|^[[:space:]]*mod tests\b' "$file" \
                       | head -1 | cut -d: -f1 || true)
        if [[ -z "$test_start" ]]; then
            test_start=999999
        fi

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            if (( line_no < test_start )); then
                rel="${file#"$ROOT/"}"
                echo "[FORBIDDEN] ${rel}:${hit}" >> "$HITS"
                found_any=1
            fi
        done <<< "$line_hits"
    done < <(find "$dir" -name '*.rs' -type f)
done

if (( found_any == 1 )); then
    echo "HirFunction analysis-phase default fields written explicitly in production code:"
    cat "$HITS"
    echo
    echo "Replace the redundant fields with ..Default::default()."
    echo "Only specify fields with non-default values at the construction site."
    exit 1
fi

echo "OK: no handwritten HirFunction analysis-phase defaults in production code."
