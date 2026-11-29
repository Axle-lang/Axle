# Sema ↔ codegen contract — `inline_hint`

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** CONTRACT of the field `HirFunction::inline_hint`. How sema stamps `None`/`Hint`/`Always` (the "shape 4" of the
sprint-11 perf note: trivial ⇒ `alwaysinline`, honoured from -O0), and how codegen translates it into an LLVM
attribute. We audit: the exhaustiveness of the projection of the variants, the absence of codegen re-derivation
(CONV-001/028), the safety of the default, and the fact that the anti-recursion / anti-bloat guarantee lives **entirely
in sema**. Distinct from the sprint-11 record `CONTRACT_HIRFUNCTION_FIELDS` (which only touched `inline_hint` in F5).
CONSOLIDATION — no edit.

---

## Summary

The contract holds on the CONV-001 axis: **codegen never re-inspects the body** — the whole decision (`folds_into_caller`,
statement counting, exclusion of cycles) lives in the sema pass `inline_decision`. One observation still open structures
the record:

1. **The safety against recursion is *sema-only* and invisible to codegen** (F3, S3). The only guard against the LLVM
   hard error "alwaysinline could not be inlined" on a recursive function is the `unfoldable` gate in
   `folds_into_caller` (sema). Codegen maps a stamped `Always` to `alwaysinline` without checking the cycle.

No S1/S2: the `None` default is fail-safe, and the sema decision is correct today. The remaining frictions are debt
(sema guard without defence in depth).

---

## Coverage matrix

| Element | Producer (sema) | Codegen consumer | Safe default? |
|---|---|---|---|
| `inline_hint: InlineHint` (`crates/0-base/axle_hir/src/program/model/function.rs:274`) | `hir_analyses::dispatch::inline_decision::run` — `f.set_inline_hint(decide(f, &unfoldable, &sizes))` (`inline_decision.rs:43-51`) | `functions/declare.rs:272` `inline_hint::attr` → `earned` (`optimization/attrs/inline_hint.rs:51-60`) | ✅ default `None` = no attribute (LLVM decides) |
| `Always` (not native, async, arena or cycle member; `@inline(always)` or ≤16 stmts) | `folds_into_caller` (`inline_decision.rs:213-226`), reached from `verdict` (`:109-162`) | `earned`: `Alwaysinline` at `-O0` or for an authored `@inline(always)`; `Inlinehint` from `-O1` for a size-derived one (`inline_hint.rs:53-55`) | ✅ never stamped on a recursive function (`unfoldable` gate) |
| `Hint` (expanded ≤32 stmts, or a body the `Always` gates withdrew) | `verdict` (`inline_decision.rs:152`): `expanded_size(f, sizes) <= INLINE_HINT_STMT_THRESHOLD` | `earned` → `AttrKind::Inlinehint` (`inline_hint.rs:56`) | ✅ soft hint, LLVM free to refuse |
| `None` | `is_native \|\| is_async` (early, `inline_decision.rs:110-115`) or fall-through (`:158-161`) | no attribute | ✅ conservative |
| Size count | `HirBlock::stmt_count` (`crates/0-base/axle_hir/src/stmt/block.rs:23`); `expanded_size` (`inline_decision.rs:185-190`) corrects it by what each `Always` callee folds, table computed by `hir_analyses/shared/inline_expansion.rs` | — | ✅ a new `HirStmtKind` is counted automatically (CONV-028); a function absent from the table falls back on its own count, never a smaller one |

SSOT thresholds: `INLINE_HINT_STMT_THRESHOLD = 32` (`crates/0-base/axle_common/src/limits.rs:212`),
`INLINE_ALWAYS_STMT_THRESHOLD = 16` (`crates/0-base/axle_common/src/limits.rs:228`), both in `axle_common::limits`.

---

## Findings

### F3 — Anti-recursion safety 100% in sema, codegen without defence (S3)
`inline_hint::attr` (`optimization/attrs/inline_hint.rs`) reads the stamp and the request and maps `Always` to
`alwaysinline` only at `-O0` or for an authored `@inline(always)`. From `-O1` a size-derived `Always` is an
`inlinehint`, so the cost model keeps the call-site decision. The bloat concern is therefore not a codegen issue; the
growth budget that bounds the program is sema's (`inline_expansion::over_budget`).

Recursion is still refused by sema alone:
- `folds_into_caller` (`inline_decision.rs:213-226`) rejects every member of `unfoldable`. `run`
  (`inline_decision.rs:43-51`) builds that set from `hir_analyses::shared::call_graph::recursive_functions`
  (`call_graph.rs:35`). An authored `@inline(always)` on a cycle member falls to `Hint` in `verdict`, not `Always`.
  Unit regression: `test_decide_inline_always_on_cycle_is_hint` (`inline_decision.rs:277`).
- Codegen has **no** defence in depth: if a sema bug stamped `Always` on a function of the cycle, the failure would be
  an opaque LLVM `alwaysinline` hard error, not an Axle diagnostic.

**Recommendation:** document that the invariant "`Always` ⇒ non-recursive" is sema-only; consider a codegen
`debug_assert` (invariant harness) verifying that `Always` does not land on a function of the cycle, to turn a future
sema bug into a catchable assertion rather than an LLVM abort.

### F4 — No codegen re-derivation; fail-safe default (info, contract OK)
Grep confirmed: `inline_hint::attr` reads only the stamp, the request and the opt level. The size detectors
`folds_into_caller` and `expanded_size` live **only** in sema (`inline_decision.rs`), and the counting rides `HirVisit`
(CONV-028). CONV-001 respected. The `None` default (via `#[default]`) is fail-safe: `run_on_clean_program` returns before
`run_analyses` when `errors` is non-empty (`hir_builder/pipeline/clean_program.rs:119-127`), so every function stays
`None` ⇒ no inline attribute ⇒ LLVM decides. No non-stamped function can become `Always` by accident.

### F5 — The `Always` doc names an `is_trivial` rule that does not exist (S4, cosmetic)
`crates/0-base/axle_hir/src/program/model/function_hints.rs:83-84` still describes `InlineHint::Always` as "the
`is_trivial` rule". No such inlining rule exists: the tier is decided by `folds_into_caller` on the statement count and
the growth budget, with no shape recognition (see the module header of `inline_decision.rs`). Documentary, not
functional. The doc should name the real rule.

---

## Drift channels

| # | Channel | Mechanism | Severity | Mitigation |
|---|---|---|---|---|
| D2 | `alwaysinline` on an authored or `-O0` `Always` ↔ sema `unfoldable` gate | codegen without defence in depth | S3 | `folds_into_caller` rejects cycle members, so an authored `@inline(always)` on a cycle member stamps `Hint` |
| D3 | `None` default vs a pass that did not run | `run_on_clean_program` returns before `run_analyses` on any error (`clean_program.rs:119-127`) | (structural) | fail-safe `None` |

---

## Synthesis

- **S1/S2:** none. The stamp is correct, codegen reads it without re-derivation, the default is fail-safe.
- **S3:** **F3** the anti-recursion/bloat guarantee is sema-only, without codegen defence (a wrong recursive `Always` = an
  opaque LLVM abort).
- **S4:** **F5** the `Always` doc names a rule that no longer exists.

**Verdict:** contract **respected** (CONV-001/028: codegen reads the stamp, never walks the body; counting through
`HirVisit`). Consolidation priority: a codegen invariant harness "`Always` ∉ cycle" (defence in depth for F3), and
the doc rewrite (F5).

**Confidence:** high — enum, `decide` pass, SSOT thresholds, and both projection sites all traced on the code.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Codegen does not check that `Always` never lands on a recursive cycle (a wrong stamp aborts LLVM without an Axle diagnostic) | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/inline_hint.rs` (a `debug_assert` beside the projection) | CONTRACT-INLINE-1 (`cleanup.md`) |
| The doc of `InlineHint::Always` names an `is_trivial` rule that no longer exists | Not started | `crates/0-base/axle_hir/src/program/model/function_hints.rs` (doc comment) | CONTRACT-INLINE-1 (`cleanup.md`) |
