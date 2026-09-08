#!/usr/bin/env bash
# Cap the size of production source files at 450 lines (excluding
# inline test modules and the `tests/` directories).
#
# Splitting beyond this threshold keeps each module focused on a
# single responsibility; the rule has driven the major splits already
# landed (`program.rs`, `visitor.rs`, `hir_dump.rs`, `render.rs`,
# `stdlib_metadata.rs`, `ty.rs`, `ops/mod.rs`, `pipeline.rs`).
#
# Counts only NON-test lines: everything before the first
# `#[cfg(test)] mod tests` / `mod tests` block. Files entirely
# devoted to tests (paths matching `*/tests/*`, `*tests.rs`) are
# skipped.
#
# A known-organic allowlist exempts files that are dense data tables
# (ABI constants, label strings, native FFI shims) where splitting
# would just move the same data around without improving cohesion.

set -uo pipefail

ROOT="${1:-$(pwd)}"
THRESHOLD=450

# Paths matching any of these patterns are exempt. Keep the list
# short and justified — every entry is technical debt deferred.
ORGANIC_ALLOWLIST=(
    'crates/0-base/axle_common/src/abi/symbol.rs'  # one `pub const NAME: &str` per linker symbol — a flat name table whose value is that every symbol reads in one place (sibling of limits.rs / labels.rs)
    'crates/0-base/axle_common/src/limits.rs'      # the shared-threshold table (CONV-007 requires one module); each constant carries its conservativity direction, so the bulk is doc comment over a flat list
    'crates/3-codegen/axle_codegen/src/labels.rs'       # LL_* string constants
    'crates/3-codegen/axle_codegen_kernel/src/builder/gep.rs'  # the pointer-arithmetic family: every further cut would spread the crate's single audited `#![allow(unsafe_code)]` to a second module, which `check_no_burst_builder.sh` documents as confined to one
    'crates/5-stdlib/axle_stdlib/build.rs'             # build pipeline
    'crates/4-runtime/axle_runtime/build.rs'            # runtime HIR→metadata extraction build script — flat per-variant export arms, no natural split
    'crates/5-stdlib/axle_stdlib/native/sys/process.rs'  # process-spawn shim — platform branches, split tracked in ledger
    'crates/5-stdlib/axle_stdlib/build_modules/metadata.rs'  # stdlib metadata table — dense, no natural split
    'crates/0-base/axle_hir/src/stdlib_metadata/types.rs'  # stdlib metadata schema — cohesive export struct definitions, no natural split
    'crates/2-sema/axle_sema/src/pretty/hir_dump/expr.rs'  # one render arm per HirExprKind — flat dispatcher, no natural split
    'crates/3-codegen/axle_codegen/src/error/msg/invariants.rs'  # internal-invariant + unsupported message table — flat, no natural split
    'crates/0-base/axle_hir/src/expr/payloads.rs'  # the HirExpr per-variant payload struct/enum definitions — one cohesive data-shape set, no natural split
    'crates/0-base/axle_hir/src/expr/mod.rs'  # the HirExprKind variant set — one documented variant per language construct; a Rust enum cannot be split across files and the exhaustiveness contract IS that enum (sibling of expr/payloads.rs)
    'crates/0-base/axle_hir/src/program/function.rs'  # the HirFunction struct definition — cohesive field set, no natural split
    'crates/0-base/axle_hir/src/program/mod.rs'  # the HirProgram state struct — one documented field per analysis result, no cohesion split (sibling of program/function.rs)
    'crates/2-sema/axle_sema/src/hir_analyses/schedule.rs'  # the analyses order table — one documented row per analysis (label, requires, entry point, ran-bit); the file's value IS that the whole order reads in one place, so any split is arbitrary
    'crates/2-sema/axle_sema/src/hir_builder/ctx/lower_ctx.rs'  # the LowerCtx state container — cohesive lowering state, no natural split
    'crates/2-sema/axle_sema/src/hir_passes/drop_insertion/mod.rs'  # the drop-insertion pass module contract + the Walker state container; the pass logic is already split across handle_stmt / handle_decl / emit_dec / walker_ops
    'crates/0-base/axle_hir/src/ty/classify.rs'      # one enumerated verdict per HirType variant per predicate — flat predicate table, no natural split
    'crates/2-sema/axle_sema/src/hir_passes/escape/arena/escape.rs'  # frame-escape walker + the rustfmt-expanded exhaustive HirExprKind no-op enumeration (compile-forced arena-UAF guard) — the overage is a flat variant list, no cohesion split
    'crates/3-codegen/axle_codegen_kernel/src/builder/ops.rs'  # kernel FnBuilder op-wrapper collection — cohesive one-statement wrappers over inkwell, split only arbitrarily
    'crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs/catalog.rs'  # one LLVM attribute set per runtime symbol — a flat table with no cohesion boundary to cut at; its projection and appliers live in the sibling mod.rs
    'crates/0-base/axle_hir/src/visitor/visit.rs'  # the HIR visitor descent skeleton — one arm per HirExprKind/HirStmtKind, the exhaustiveness contract lives in one match, no cohesion split
    'crates/0-base/axle_hir/src/visitor/visit_mut.rs'  # the mutable twin of visit.rs — same one-arm-per-kind exhaustive descent skeleton, the CONV-028 contract lives in one match, no cohesion split
    'crates/2-sema/axle_sema/src/hir_analyses/param_ref_attrs.rs'  # per-variant reference-attribute walker — flat HirExprKind enumeration, no natural split (sibling of escape/arena/escape.rs)
    'crates/2-sema/axle_sema/src/error/code.rs'  # the E0xxx catalogue — one documented variant per diagnostic plus the wire list that must name every one; a Rust enum cannot be split across files, and splitting the docs off the codes is what the file exists to prevent
    'crates/0-base/axle_hir/src/stmt/mod.rs'  # the HirStmtKind variant set — one documented variant per statement construct; a Rust enum cannot be split across files and the exhaustiveness contract IS that enum (sibling of expr/mod.rs)
    'crates/0-base/axle_hir/src/stmt/payloads.rs'  # the HirStmt per-variant payload struct/enum definitions — one cohesive data-shape set, no natural split (sibling of expr/payloads.rs)
    'crates/2-sema/axle_sema/src/hir_passes/drop_insertion/collectors.rs'  # the drop-insertion collector visitors (moved-out / transition-consumed / explicit-freed / handle-close / owning-enum), each a flat exhaustive HirVisit carrying its soundness rationale inline; the pass logic is already split across mod / handle_stmt / handle_decl / emit_dec / walker_ops (sibling of escape/arena/escape.rs)
    'crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs'  # collection-construct lowering (list / map / set literals + element ops) — one cohesive per-construct dispatch, the overage is the flat construct enumeration
    'crates/2-sema/axle_sema/src/hir_passes/async_lowering/segments.rs'  # the async state-machine segmentation — one cohesive suspension-point split walk, no natural cohesion boundary within a single machine's segmenter
)

# One awk pass over every crate `.rs` file emits `<boundary> <total> <path>`
# per file, replacing the per-file `wc -l` + `test_boundary_line` awk fork
# (~1800 forks over ~900 files). The boundary detection MIRRORS
# `tools/lib/test_boundary.sh` (a `#[cfg(test)]` counts only when it guards a
# `mod` declaration) — keep the two in sync; `999999` marks a file with no
# inline test module.
report=$(find "${ROOT}/crates" -name '*.rs' -type f -print0 | xargs -0 -r awk '
    function flush(   i, j, b) {
        if (cur == "") return
        b = 999999
        for (i = 1; i <= n; i++) {
            if (buf[i] ~ /^[[:space:]]*mod[[:space:]]+tests\b/) { b = i; break }
            if (buf[i] ~ /^[[:space:]]*#\[cfg\(test\)\]/) {
                if (buf[i] ~ /\bmod[[:space:]]/) { b = i; break }
                j = i + 1
                while (j <= n && (buf[j] ~ /^[[:space:]]*#\[/ || buf[j] ~ /^[[:space:]]*$/)) j++
                if (j <= n && buf[j] ~ /^[[:space:]]*(pub[[:space:]]*(\([^)]*\))?[[:space:]]*)?mod[[:space:]]/) { b = i; break }
            }
        }
        print b, n, cur
    }
    FILENAME != cur { flush(); cur = FILENAME; n = 0 }
    { buf[++n] = $0 }
    END { flush() }
')

hits=""
while read -r boundary total file; do
    [[ -z "$file" ]] && continue
    rel="${file#"$ROOT/"}"
    # Skip dedicated test files / dirs.
    case "$rel" in
        */tests/* | *tests.rs | */test_*.rs) continue ;;
    esac
    # Skip allowlisted organic files.
    skip=0
    for pat in "${ORGANIC_ALLOWLIST[@]}"; do
        case "$rel" in
            *"$pat"*) skip=1; break ;;
        esac
    done
    ((skip == 1)) && continue

    if ((boundary > total)); then
        prod_lines=$total
    else
        prod_lines=$((boundary - 1))
    fi

    if ((prod_lines > THRESHOLD)); then
        hits+="${prod_lines} ${rel}"$'\n'
    fi
done <<<"$report"

if [[ -n "$hits" ]]; then
    echo "Files over ${THRESHOLD} production lines (excluding inline tests):"
    printf '%s' "$hits" | sort -rn | awk '{printf "  %5d  %s\n", $1, $2}'
    echo
    echo "Split the file into focused submodules or, if the bulk is a"
    echo "data table with no natural cohesion split, add the path to"
    echo "ORGANIC_ALLOWLIST in this script with a one-line justification."
    exit 1
fi

echo "OK: every production file ≤ ${THRESHOLD} non-test lines."
