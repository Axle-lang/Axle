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

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/2-sema/axle_sema/src"
    "${ROOT}/crates/3-codegen/axle_codegen/src"
)

# Grep pattern — any of the analysis-phase sentinel fields written explicitly.
# Alternation is `|` (this runs under `grep -E`; a `\|` there is a *literal*
# pipe, which is why the earlier BRE-style pattern silently never matched).
#
# `link_name: None` is deliberately NOT matched: it is a field of the
# `HirFunctionBuilder` struct too (its `new` seeds `link_name: None`), and this
# line-based grep cannot tell a `HirFunction { … }` literal from the builder's
# own field init — so matching it is a false positive. The six fields below are
# unique to `HirFunction`, so they scope the check without that ambiguity.
PATTERN='fp_mode:[[:space:]]*.*FpMode::default\(\)|may_throw:[[:space:]]*false|uses_arena:[[:space:]]*false|ctor_inits_all:[[:space:]]*false|effective_return_type:[[:space:]]*.*HirType::Unit|inline_hint:[[:space:]]*.*InlineHint::'

# The helper drops tests.rs/*_tests.rs/src/tests; the extra `grep -vE
# '/tests/'` preserves the original's broader `*/tests/*` whole-file skip.
hits=$(scan_production_hits "$PATTERN" "${TARGETS[@]}" | grep -vE '/tests/' || true)

if [[ -n "$hits" ]]; then
    echo "HirFunction analysis-phase default fields written explicitly in production code:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Replace the redundant fields with ..Default::default()."
    echo "Only specify fields with non-default values at the construction site."
    exit 1
fi

echo "OK: no handwritten HirFunction analysis-phase defaults in production code."
