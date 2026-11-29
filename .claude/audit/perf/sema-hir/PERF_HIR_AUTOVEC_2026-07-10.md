# Perf HIR — Auto-vectorization

> Last review: 2026-11-29

**Lens:** perf
**Scope:** `hir_passes/loops/auto_vectorize/{mod.rs, emit.rs, legality.rs, reduce.rs}`

---

## Established facts

**`fp_mode` default = `FpMode::Contract`** (`axle_hir/src/program/model/function_hints.rs`, `#[default] Contract`): FMA contraction is legal without opt-in, reassociation is not. `@float(fast)` / `@float(strict)` **are wired**: the annotation words are `@float(fast | strict | contract)` (`crates/0-base/axle_ast/src/declaration/annotation.rs:47`), and the result is carried on the function. Both at once are rejected by `SemanticError::conflicting_axis_annotation` (`hir_builder/annotation/report.rs`). An optimisation that reassociates is therefore **gated on the function's `fp_mode`**, not frozen.

**`arith_vector` guards the division.** It calls `emit_vector_div_guard` for `Div`/`Mod` (`axle_codegen/src/hir_codegen/ops/arith.rs:283`, body `ops/vector_div_guard.rs:29`).

**Real scope.** `array_idioms` runs in the pre-check and absorbs pure fill/copy. `auto_vectorize` sees only **arithmetic** loops (map, zip-map, AXPY, integer reduction). `strength_reduce` runs **after** it, so `s[i] * 2` is not reduced to `s[i] << 1` before it passes.

---

## Status per finding

| # | Finding | State |
|---|---|---|
| P3-b | Strided / gather access | **OPEN, L** — new `VectorOp` |
| P3-c | Widening lane-wise maps | **OPEN, L** — `build_vec` arm for `VectorOp::Convert` |

Reductions are covered by `analyze_reduction` (`hir_passes/loops/auto_vectorize/reduce.rs:96`): it targets a `Local` accumulator, splats the identity, accumulates `vacc = vacc ⊕ build_vec(rhs)`, reduces horizontally (`VectorOp::Sum`, emitted `reduce.rs:358`), and leaves a scalar tail. It is **gated on the operator and on the function's `fp_mode`**: only `ArithOp::Add` passes, and a float element is refused unless `fp_mode == FpMode::Fast` (`reduce.rs:150` on the unified type, `:172` on the vector element). Integer addition is exactly associative; a float reduction reassociates, which is legal only under `Fast`. There is no `VectorOp::Product`: operators other than `+` leave the loop scalar whatever the type.

---

## P3-b / P3-c — new `VectorOp`s required

`build_vec` has no arm for a strided/gather access nor for a widening lane-wise conversion. `VectorOp` (`axle_hir/src/expr/vector_op.rs:55`) has no `Gather` variant, so P3-b first needs a new vector-op variant. It does have `Convert { to }`, which `build_vec` does not rebuild, so P3-c needs the `build_vec` arm and its legality rather than a new variant. Effort L each.

---

## Legality invariants

Same-index restriction (`mod.rs`), the bounds the rebuild owes (`bounds::owed_prechecks`, `auto_vectorize/bounds.rs:128`, fed by the buffers the `build_vec` walk reads, `VecBuild` at `auto_vectorize/mod.rs:217`), and neutralisation of the degenerate span `hi < lo` by the signed truncation of `build_n_vec` (`auto_vectorize/emit.rs:354`), the property being documented beside it as load-bearing. No fp reassociation outside `FpMode::Fast`. No elision of an OOB trap nor of a division-by-zero trap. `legality::select_lanes` (`legality.rs:36`) narrows down to the width the trip count fills (`None` = leave scalar), selected by `SimdCapabilities::max_lane_bits()` (`axle_common/src/target_features.rs:243`) against `SIMD_AVX2_LANE_BITS` / `SIMD_AVX512_LANE_BITS` (`axle_common/src/limits.rs:542,546`).

---

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| P3-b strided / gather access | Not started | a new `VectorOp` variant (`axle_hir/src/expr/vector_op.rs`), then `build_vec` in `hir_passes/loops/auto_vectorize/` and its codegen lowering | §931 |
| P3-c widening lane-wise maps | Not started | the `build_vec` arm for `VectorOp::Convert { to }` (the variant exists), then its legality and codegen lowering | §932 |
