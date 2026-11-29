# Sprint-11 — perf / sema-hir

> Last review: 2026-11-29

Eight sheets, one per HIR pass family. Each one lists only the **open** points any more
(with their blocking prerequisite) or those explicitly **refused / deferred** for
reasons of soundness.

| Sheet | What remains |
|---|---|
| `PERF_HIR_STRENGTH_PEEPHOLE` | `x*(2^k±1)` — REFUSED (benchmark-gated) |
| `PERF_HIR_LICM` | `ForIn`; invariance across a pointer store (blocked: no alias analysis) |
| `PERF_HIR_AUTOVEC` | gather / widening convert (L) — new `VectorOp`s |
| `PERF_HIR_CSE_GVN` | F3 (absent aliasing disjointness fact); F6 PRE (dominators present, PRE still to write) |
| `PERF_HIR_INLINE_TRE` | P2-c / P3-c (sema-upstream gain only); P3-e (roadmap) |
| `PERF_HIR_MONOTONIC_SLOT` | S1 coalescing (absent HIR field); S3 lambda (absent table) |
| `PERF_HIR_ARRAY_IDIOMS` | P2-c (2D); P3-b (`lower_mode`); P1-c (`noalias` read door absent) |
| `PERF_HIR_ALLOC_ROUTING` | F2 (bounded form; literal merge refused); F5/F9 REFUSED; F6/F7/F8 blocked/deferred |

## Established facts

These facts frame the reasoning of every sheet. Check them before reopening a finding.

- **Signed arithmetic wraps.** `+ - *` emit bare LLVM ops, without `nsw` / `nuw`,
  without guard. Only `Div` / `Mod` trap (zero divisor, `INT_MIN / -1`). LICM hoists are
  legal; `x * -(2^k) → -(x << k)` is exact.
- **`FpMode` default = `Contract`**: FMA contraction is legal without opt-in, reassociation
  is not. `@float(fast)` / `@float(strict)` **are** wired (the annotation spelling in
  `axle_hir/src/program/model/function_hints.rs`), so a source can reach `Fast`, and an
  optimisation that reassociates is **gated on the function's `fp_mode`**, never
  unconditional.
- **A parameter's ownership is not read from its type.** A class parameter is spelled
  `HeapOwned(User(..))` whether it is borrowed or owned. The fact lives in
  `HirParameter.ownership`.
- **`f.locals` has holes.** A `for-of` induction carries a `LocalId` with no `HirLocal`.
  Every minting goes through `LocalMinter::for_function(f)` + `commit_to(f)` —
  `max(locals) + 1` aliases a live induction.
- **`CallEffect` does not carry purity.** It lives in `HirProgram::purity`
  (`axle_hir/src/program/hir_program.rs:179`), deliberately absent from the `Call` node
  (`axle_hir/src/expr/call_effect.rs`). A pass that needs it runs `hir_analyses::effects::purity`
  and takes a snapshot, as `licm` does (`licm/mod.rs`).
- **The LLVM `AlwaysInliner` runs from `-O1`**, and "shape 4" stamps `Always` on every body
  of ≤ 16 statements (the `-O0` pipeline is empty). The HIR inline has no runtime value left.
- **`strength_reduce` runs after `auto_vectorize`** (`build_vec` has no `BitBinary` arm);
  the `requires` edge lives in `transforms_schedule/post_check.rs:195`.
- **A dominator tree exists** (`axle_sema_kernel/src/graph/dominators.rs` +
  `graph/dominance/`), consumed by `bounds_dom` and `bounds_redundancy`: a sheet that
  invokes "no dominators" as a blocking prerequisite is wrong.

The deferred items, with the prerequisite blocking each, are in
[`../../../roadmap/optimisations.md`](../../../roadmap/optimisations.md).
