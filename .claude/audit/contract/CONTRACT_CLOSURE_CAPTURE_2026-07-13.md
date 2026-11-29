# Sema ↔ codegen contract — Closure capture

**Date:** 2026-07-13
> Last review: 2026-11-29

**Lens:** CONTRACT of closure capture. Sema stamps the **captured set**, the **mode** of each capture, the
**tier** of the environment and the **co-owned fields**; the codegen thunk (`closures/`) only transcribes.
New angle: the sprint-11 note ("lambdas not lowered, `HirCallTarget::Lambda` never emitted, codegen
`internal_err`") is **out of date** — non-async closures are now **lifted** to top-level `HirFunction` and the
codegen really emits the environment (malloc/alloca, GEP, store, fat pointer, refcount). The audit therefore covers
the **real** contract in place: environment layout, inc/dec pairing of the refcounts, and the safety of the `Stack`
tier.

---

## Summary

**Major update versus sprint-11.** Closure dispatch exists and is complete:

- The HIR carries `HirExprKind::Closure(HirClosure)` (`expr/mod.rs:586`), `FnValue` (`:579`), `EnvCapture(u32)`
  (`:592`); the capture contract lives in `expr/closure.rs` (`HirClosure` `:130`: `fid`, `captures`, `env_tier`;
  `Capture` `:82`: `source/ty/mode/refcount_on_capture`; `EnvTier` `:40`; `ClosureEnvLayout` `:27`; `OwnedEnvField`
  `:112`).
- The codegen `closures/` folder emits: `lower_closure` (`create.rs:22`) builds the environment according to the stamped tier,
  stores each capture, increments the co-owned `Shared<T>`, and assembles the fat `{code, env}`; `lower_env_capture`
  (`capture.rs:22`) reads the i-th field from the trailing parameter; `lower_drop_closure_env` (`drop_env.rs:24`) releases the heap
  environment by decrementing each owned field.
- **`HirCallTarget::Lambda` does not exist** (`call_target.rs:31-61`) — the call of a function value goes through
  `HirCallTarget::Indirect` (`:56-61`, split of the fat pointer + environment as a trailing argument,
  `hir_codegen/expr/calls.rs:120`). The marker `LAMBDA_LEAKED_PAST_SEMA` (`error/msg/gate_violations.rs:13`, used at `stubs.rs:28`, `dispatcher.rs:202`) now concerns only
  the **async residue** `HirExprKind::Lambda(_)`, rejected E0700 (`hir_checks/unsupported_features.rs:66`; E0700 factory `error/msg/unsupported.rs:23`).
- The body of a non-async lambda is **lowered through all passes**: it is hoisted into a `HirFunction`
  (`hir_builder/expr/ctrl/lambda.rs:221`, `hoist`), so it is visited like any function (`visitor/visit.rs:86-93`) — the sprint-11 fear
  (index_signedness/escape not descending into the body) is **lifted**.

The contract "sema decides, codegen transcribes" is **broadly respected**: the environment struct type is derived
identically on both sides (same stamped `field_tys`), the tier / the inc / the dec are all HIR facts (CONV-001,
made explicit in the `closures/mod.rs` module doc).

Findings: a **drift channel that is structurally hot** — the safety of the `Stack` tier relies **entirely** on the
completeness of the escape analysis (S1-latent).

---

## Coverage matrix

| Fact | Stamped by (sema) | Read by (codegen) | State |
|---|---|---|---|
| captured set + order | `lambda_capture.rs:87` (`scan_captures`) → `HirClosure.captures` | `lower_closure` loop (`create.rs:22-66`) | ✅ |
| `CaptureSource` (Local/Param/SelfRecv) | `closure.rs:56` (definition) | `read_capture_source` `create.rs:76` (SelfRecv → `internal_err`) | ✅ SelfRecv rejected upstream E0700 |
| `CaptureMode` (ByValueCopy Stage 1) | `closure.rs:67` (definition) | not read (implicit copy) | ✅ Move/Borrow reserved |
| `env_tier` (Stack/Heap/Shared) | escape `promoter.rs:68-72` | `lower_closure` `create.rs:34-39` (Shared → `internal_err`) | ✅ |
| `refcount_on_capture` (inc) | escape `promoter.rs:87-92` | `lower_closure` `create.rs:40-66` (`emit_refcount_inc_ptr`) | ✅ |
| `ClosureEnvLayout.field_tys` | `hoist` `lambda.rs:221` → `HirFunction.closure_env` | `env_struct_type` `env_layout.rs:20` (2 sides) | ✅ identical derivation |
| `owned_fields` (dec at teardown) | `drop_insertion/program/closure_env.rs:129` (`closure_env_drop`, filtered on `refcount_on_capture`) → `DropClosureEnv` | `lower_drop_closure_env` `drop_env.rs:24` | ✅ derived from the same stamp as the inc |
| env slot = trailing parameter | hoisting appends the env after the user parameters | `env_slot` `capture.rs:44` | ✅ coupling |

---

## Findings

> **Re-verified on 14 September 2026.** F3 has gone: `lower_env_capture` no longer takes a `result_ty` and reads
> at the type the environment layout gives the field. On F2, the generic claim holds, but the **two named routes are
> closed**: a store into a heap field goes through `store_lands_in_frame` → `mark_if_heap` (which has a `Closure`
> arm), and a capture into another closure is refused by E0700 / E0731.


### [S1] F2 (latent) — The safety of the `Stack` tier relies entirely on the completeness of the escape analysis

**Problem.** An `EnvTier::Stack` allocates the environment in the creator's frame via `entry_slot`
(`closures/create.rs:37`); the `env` half of the fat pointer `{code, env}` then points **into the stack of the
creator's frame**. The tier is chosen by the escape promoter, which **downgrades Heap→Stack only if the `Closure`
does not escape** (`promoter.rs:68-72`).

**Why.** Correctness depends 100% on the escape analysis detecting **all** the escape routes of a closure value:
return from a function, store into a field of a heap object, capture into **another** closure, passing to
`spawn`/`await`, insertion into a collection. If a single route is missed, a `Closure` marked `Stack` that outlives
the creator's frame leaves a **dangling** `env` → use-after-free at the first `EnvCapture`. The codegen has no
safeguard: it transcribes the stamped tier (`internal_err` only for `Shared`, `create.rs:39`). This is the worst scenario
(silent UAF) if the escape analysis regresses.

The direction of the default is right: `env_tier` is born `Heap` at the lowering of the lambda (`ctrl/lambda.rs:178`)
and `Stack` requires a proof of confinement (`closure.escape.is_confined()`), the closure argument passed to a call
being classed as escaping by default (`escape/collector/mod.rs:190`). The sample
`tests/samples/compile_pass/functions/closure_capture_escaping_heap.axle` exercises the return of a closure and the
re-invocation of an earlier closure — an escaping `Stack` would segfault there.

**Fix.** Extend the coverage to the escape routes that the sample does not exercise: capture-into-closure and
store-into-heap-field. The `Stack` tier being an optimisation, an analysis defect must always **fall back to
`Heap`** (fail-safe), never leave an escaping `Stack`.

**Ref.** `crates/3-codegen/axle_codegen/src/hir_codegen/closures/create.rs:37-39` ;
`crates/2-sema/axle_sema/src/hir_passes/memory/escape/promoter.rs:68-72` ;
`crates/2-sema/axle_sema/src/hir_passes/memory/escape/collector/mod.rs:138` and `collector/walk.rs:301` (`store_lands_in_frame`).


## Drift channels

| # | Stamped fact | Source pass | Read by codegen | Risk if divergent | Guard |
|---|---|---|---|---|---|
| D1 | `refcount_on_capture` (inc) **and** `owned_fields` (dec) | promoter (a single stamp; `closure_env_drop` filters on it) | `create.rs:40-66` / `drop_env.rs:24` | — | inc and dec derived from the same field ✅ |
| D2 | `env_tier` | escape promoter | `create.rs:34-39` | escaping Stack → dangling env → UAF | expected fail-safe = Heap; `internal_err` only for Shared (F2) |
| D3 | `ClosureEnvLayout.field_tys` | hoisting | `env_struct_type` 2 sides | layout mismatch store/load | derived **identically** on both sides ✅ |
| D4 | env slot = `f.params.len()` | hoisting (trailing env) | `capture.rs:44` | wrong parameter read as the env | "the env is always appended last" coupling — by construction ✅ |
| D5 | `CaptureSource::SelfRecv`, `EnvTier::Shared` | gates E0700 / Stage 1 | `internal_err` (`create.rs:39,83`) | — | typed rejections ✅ |

Channel **D2** is the hottest: it can lead to a UAF and is protected by no Rust exhaustiveness — it depends on the
completeness of an analysis.

---

## Prioritised synthesis

| Prio | ID | Sev. | Subject | Action |
|---|---|---|---|---|
| 1 | F2 / D2 | S1 (latent) | `Stack` tier = safe only if the escape analysis catches every closure escape | Cover capture-into-closure and store-into-heap-field with samples; fail-safe = Heap |

**Healthy points confirmed:** the lift of non-async lambdas to `HirFunction` makes the body go through all passes
(sprint-11 fear lifted); `env_struct_type` derived identically for store/load (CONV-001); the capture inc and the
teardown dec are derived from the same stamped field (`refcount_on_capture`), guarded by
`tests/samples/compile_pass/functions/closure_capture_shared.axle`; `SelfRecv`, `EnvTier::Shared`, async lambda all
rejected by typed gates; the closure call goes through `Indirect` (fat pointer split), no `HirCallTarget::Lambda`.

**Verdict: NEEDS WORK** — no active bug confirmed, but channel D2 carries a latent UAF risk on the escape routes that
no sample exercises.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `Stack` safety relies on the escape analysis: no sample exercises the capture-into-closure and store-into-heap-field routes, and the fail-safe fallback to `Heap` is a convention, not a check | Not finished | `tests/samples/compile_pass/functions/` (new samples beside `closure_capture_*.axle`); `crates/2-sema/axle_sema/src/hir_passes/memory/escape/promoter.rs` | §896 |
