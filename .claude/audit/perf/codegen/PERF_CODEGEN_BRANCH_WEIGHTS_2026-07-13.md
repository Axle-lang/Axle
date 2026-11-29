# Perf codegen — `!prof` branch weights on the guards

**Date:** 2026-07-13
**Lens:** perf — which guard branches remain without a `!prof` profile, leaving the cold path inline in
the hot path

> Last review: 2026-11-29

Read-only audit of the attachment of branch weights. Scope: `optimization/metadata/branch_weights.rs` (the
infrastructure), every attachment site (`git grep branch_weights::`), and the guard emitters that *should*
consume a profile: `runtime/call_builder.rs` (bounds/div/oob), `exceptions/post_call_check.rs` (unwind),
`alloc/refcount/` (inc/dec), `expr/match_expr.rs` (match arms). Sites whose gain depends on a bench:
**(to be confirmed)**.

---

## Summary

The `!prof` infrastructure is mature. `BranchProfile` (`branch_weights.rs:43`, weight table `:72`) covers
seven patterns: `ExceptionUnwind` (1/2000), `RuntimeErrorGuard` (1/1000), `LoopContinuation(HirTripCount)`,
`NullCheck` (256/1), `UserColdArm` (1/1000), `ArenaChunkExhausted` (1/1000) and `LastStrongRelease` (a
marker on the last-drop edge, no skew), with `attach` (`:106`) / `attach_flipped` (`:117`) according to the
direction of the physical predicate. `LoopContinuation` is
**parameterised by the trip count stamped by sema** (`HirLoopMeta::trip_count`): `loop_backedge_weight`
(`:92`) gives `(n, 1)` for `AtMost(n)` and saturates at `UNKNOWN_LOOP_BACKEDGE_WEIGHT = 1024` (`:27`), which is
also the `Unknown` fallback.
**The runtime guards are profiled.** Most of them go through `emit_runtime_guard`
(`runtime/call_builder.rs:232`); its `emit_guard_with` (`:256`) attaches `RuntimeErrorGuard` at `:277`. Callers:
division by zero / INT_MIN (`ops/div_guard.rs:189`, `ops/vector_div_guard.rs:92`), array size
(`mem/array_alloc_guards.rs:60`, `mem/array_size.rs:225`), overflow (`ops/overflow.rs:223`), refcount
(`alloc/refcount/inc.rs:87`, `dec.rs:194`). Bounds checks attach the profile directly in
`mem/index/length.rs:170`, as do `builtins/string_clone.rs:136` and `expr/narrow_guard.rs:124`. The loop
back-edges (`loops/emit.rs:127`, `loops/range/compare.rs:91`), the null-coalesce narrowing
(`expr/control.rs:78`), the safe-navigation fields (`mem/field.rs:193`) and the `if` arms proven cold by
`hir_analyses::cold_fn` (`stmt/if_stmt.rs`, `attach_cold_arm`, read from `read/program.rs:58`) are profiled.
The arena has its own (`alloc/arena_inline.rs:399`, `alloc/arena_alloc.rs:230`).

The gaps are **real cold branches that are not marked** — each leaves LLVM to treat the abort/rare path as
equiprobable, inlining it into the hot window and polluting the prediction. No *incorrect* profile was found.

---

## Findings

### [S2] — `match` arms carry no `!prof`
**`expr/match_expr.rs:120, 125`**

Each arm emits `cg.ir().cond_br(matches, on_match_bb, next_bb)` (`:120`) and, if guarded, a second `cond_br`
(`:125`) — **with no weight at all**; `branch_weights` is not even imported in the file. A `match` with a
dominant arm and rare arms (token dispatch, an enum with an error variant, an AST walk with a frequent case)
gets a 50/50 layout per branch.

- **Problem.** The most frequent path is not guaranteed to fall through; LLVM may place a rare arm first,
  lengthening the I-cache window of the hot case and breaking the prediction on the `icmp/br` cascade (cf. the
  SWITCH record: this `match` is already a cascade, so the layout counts double).
- **Why.** The `match` is the hottest dispatch construct of a compiler; even a rough profile (last arm / `_` =
  cold, or frequency per arm) pays off across the whole tree.
- **Fix (sema side).** The `cold_fn` analysis that already feeds `UserColdArm` on `if` (`stmt/if_stmt.rs:127-145`)
  extends naturally to `match` arms: `cold_if_arms` is today keyed on `if` statement ids, so no stamp reaches a
  `match` arm. Stamp a "cold arm" bit (an arm that `throw`s or calls a `cold` function on every path), that
  `match_expr` would read to `attach(UserColdArm)`. Failing that, mark a non-exhaustive guard arm as cold
  trivially.
- **Ref.** `expr/match_expr.rs:56` (`match_expr`); `stmt/if_stmt.rs:138-147` (pattern already in place);
  `read/program.rs:58` (access to `cold_if_arms`).

### [S3] — The refcount inc/dec null-skip is not profiled
**`alloc/refcount/inc.rs:65` (`emit_refcount_inc_ptr`, `:54`), `alloc/refcount/dec.rs:78` (decrement)**

`emit_refcount_inc_ptr` (`inc.rs:54`) opens a kernel `NullGuard` for a `MaybeNull` pointer (`inc.rs:65`): the
skip on a null pointer. The guard's branch does not carry `NullCheck`. The overflow guard goes through
`emit_runtime_guard` (profiled `RuntimeErrorGuard`, `inc.rs:87`), and the last-drop edge carries
`attach(LastStrongRelease)` (`dec.rs:252`).

The branch is today **gated** on a `PointerNullability` parameter (re-exported from `axle_hir`,
`refcount/mod.rs:40`): `NonNull` emits **no branch** at all (`inc.rs:74`). The producers of the fact are
`PointerNullability::of_operand` (`axle_hir/src/verdict/abi.rs:153`) and `of_direct_type`
(`verdict/abi.rs:123`). A `Shared<T>` proven non-null therefore pays nothing any more; the `MaybeNull` residue
is what remains unweighted.

- **Problem.** Each `Shared<T>::clone` / drop *on a `MaybeNull` pointer* inserts a null branch that LLVM judges
  equiprobable, whereas the non-null case remains the most common; the `do_bb` (atomicrmw + guard) stays inline
  on the hot path.
- **Why.** The refcount inc/dec is laid out in bulk (closure capture, shared aliasing); this is exactly the
  `NullCheck` case (true = null = cold) → `attach_flipped(NullCheck)`.
- **Fix.** Attach `branch_weights::attach_flipped(cg.context, br, NullCheck)` on the null guard's branch, as
  `mem/field.rs:193` and `expr/control.rs:78` already do for the same predicate. No new fact.
- **Ref.** `alloc/refcount/inc.rs:65`, `alloc/refcount/dec.rs:78` vs `mem/field.rs:193`, `expr/control.rs:78`.

### [S3] — The `switch` of the enum drop and of trait dispatch carries no `!prof`
**`stmt/drop_enum.rs:117` ; `expr/trait_dispatch.rs:77`**

The two tag switches are opened through the kernel's `TagSwitch` (`stmt/drop_enum.rs:117`,
`expr/trait_dispatch.rs:77`, closed at `trait_dispatch.rs:115`) and carry no weight. A `switch` accepts `!prof`
(one entry per case + default). The `default_bb` of an enum drop is often the case
"no variant to release" or a dead target; marking it cold would guide the layout.

- **Problem.** On an enum with a dominant variant (an `Option`-like where `Some` is almost always taken), the
  default/rare cases are not deprioritised.
- **Why.** A moderate gain, limited to hot enum/trait dispatches.
- **Fix.** Extend `branch_weights` with an `attach_switch(profile per case)` helper; it requires a frequency per
  variant (a sema fact to create) or, at least, a low weight on the `default_bb` when sema knows it is
  unreachable.
- **Ref.** `stmt/drop_enum.rs:117`, `expr/trait_dispatch.rs:77`; kernel `regions::TagSwitch`. No `attach_switch`
  exists in `crates/`.

### [S4] — `LoopContinuation`: the back-edge is marked, but not the early exit
**`loops/emit.rs:127`, `loops/range/compare.rs:91`**

The back-edges carry `LoopContinuation`. The internal conditional `break`s (early exit) remain unprofiled:
`stmt/break_continue.rs` emits only an unconditional `br` (`:76`), and a conditional `break` goes down through
`stmt/if_stmt.rs`, weighted only when `cold_if_arms` covers it. In a `while` with a rare `break` (a linear
search that finds early), the break branch is treated as equiprobable.

- **Problem.** Sub-optimal layout of the body when the exit is rare — minor.
- **Fix.** Observation; it would need a "break frequency" fact that sema does not compute. Deferred.
- **Ref.** `loops/emit.rs:127`, `stmt/break_continue.rs:76`, `stmt/if_stmt.rs`.

---

## Prioritised synthesis

| # | Severity | Site | Unprofiled branch | Fix | Sema fact |
|---|---|---|---|---|---|
| 1 | S2 (M/L) | `expr/match_expr.rs:120,125` | `match` arms (hot dispatch) | `attach(UserColdArm)` on cold arms | extend `cold_if_arms` to arms (exists for `if`) |
| 2 | S3 (S) | `alloc/refcount/inc.rs:65`, `dec.rs:78` | refcount null-skip, `MaybeNull` residue | `attach_flipped(NullCheck)` | none (`PointerNullability` already elides the `NonNull` case) |
| 3 | S3 (M) | `stmt/drop_enum.rs:117`, `expr/trait_dispatch.rs:77` | `switch` without weights | `attach_switch` helper + cold default | a frequency per variant (to create) |
| 4 | S4 (L) | `loops/emit.rs` | rare internal `break` | — | deferred |

**Verdict.** The `!prof` infrastructure is well designed and **all the runtime abort guards are correctly
cold** — the base is sound, and it has been refined: `LoopContinuation` reads the stamped trip count instead of a
fixed 1024/1, and the refcount null-check **disappears entirely** when the pointer is proven `NonNull`. The
broadest net gain remains [S2]: the `match`, the hottest dispatch construct, gets no weight although the
`cold_if_arms` channel feeding `UserColdArm` already exists for `if`. [S3-2] (the `MaybeNull` residue of the
refcount null-skip) is a trivial fix with no new fact — same predicate, same helper as `mem/field.rs`, already in
place. These two first; the `switch` weights (S3-3) require a per-variant frequency analysis and wait.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `match` arms carry no branch weight (cold arms laid out as likely) | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs`; a sema "cold arm" stamp beside `cold_if_arms` | §891 |
| The refcount null-skip branch on a `MaybeNull` pointer is not weighted | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/refcount/inc.rs` (`emit_refcount_inc_ptr`) and `alloc/refcount/dec.rs` | §892 |
| The `switch` of the enum drop and of trait dispatch carries no weight | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/drop_enum.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs`; needs a per-variant frequency | §893 |
