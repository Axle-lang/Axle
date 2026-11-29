# Contract sema↔codegen — Purity / `CallEffect`

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** CONTRACT of purity. Per-function purity lives in `HirProgram::purity` (an auxiliary table
`HashMap<FunctionId, PurityInfo>`), **not** on the `Call` node (`CallEffect` only carries per-site facts). We audit:
where purity is computed, **who actually reads it** (the lens presumes CSE/LICM/codegen), the safety of the default (a
missing entry must never mark a function impure as `memory(none)`), and the interaction with `may_throw` / `nounwind`.
CONSOLIDATION — no edit.

---

## Summary

The CONV-001 contract holds for the field `memory_effect`: codegen reads `PurityInfo` off the table and packs it verbatim
into the LLVM 21 `memory(...)` attribute, without re-walking the HIR shape. Two asymmetries to document:

1. **The table `HirProgram::purity` has three readers and two writers** (F1). Codegen reads it through the surface
   `read::function` (`read/function.rs:313-317`, consumed at `declare.rs:287`); **LICM reads it too** — `licm/mod.rs:100-102`
   runs `hir_analyses::purity` then snapshots `program.purity` into `HoistFacts` (`licm/mod.rs:117-118`), and
   `is_hoistable_call` (`invariance.rs:293-305`) hoists a `Call` whose entry says `memory_effect == MemoryEffect::None` and which is not
   in `may_throw`; `hir_analyses::layout::field_inline::scan` reads `no_free` (`layout/field_inline/scan.rs:128-137`). **CSE**, for its part, stays blind
   to the table and counts every call as a write (`cse/writes.rs:120-127`). On the write side, `nofree.rs:127` raises
   `no_free` from the call graph, in addition to `purity::run`.
2. **Two catalogues of native purity, partitioned by symbol** (F2, S3). `runtime_attrs::apply_if_readonly_query`
   (`runtime_attrs/plan.rs:78`, `CATALOG` in `runtime_attrs/catalogue.rs:182`) stamps `memory(read)`/`nofree`/`willreturn` on the runtime readers from a
   hard-coded table, keyed by symbol name; sema now has a second one, `native_purity` (`purity.rs:171-177`), keyed on
   `link_name` for the libm operations. The two are **deliberately disjoint**, with the non-overlap pattern written on both
   sides (`purity.rs:38-40,156-170`). The drift channel remains: if a runtime symbol became impure but stayed `readonly` in
   the catalogue, LLVM would CSE/hoist a really impure call → miscompile.

The `memory_effect` field itself is **doubly safe**: the walker classifies any function containing a call or a branch as
`Unknown`, and `run` inserts the entry only if `info != PurityInfo::default()` (`purity.rs:99`) — a fully impure function
classifies exactly at the default and is **never inserted** → absent key → no attribute → full read/write. No S1/S2.

---

## Coverage matrix

| Fact | Producer (sema) | Consumer | Safe default? |
|---|---|---|---|
| `PurityInfo{memory_effect,no_free,no_sync}` (`analysis.rs:84-88`, table `program/hir_program.rs:179`) | `hir_analyses::purity::run` (`purity.rs:78-107`) — insert gated `!= default` (`:99`); **second writer** `nofree.rs:127` via `purity.rs:130` (`.entry().or_default()`) | codegen `declare.rs:287` via `read/function.rs:313-317`; **also** `licm/invariance.rs:293-305` and `layout/field_inline/scan.rs:128-137` | ✅ absent ⇒ full `memory(...)`; `Unknown` no-op |
| `memory_effect` → `memory(none/read/argmem…)` | intra-function classification, four ways (`classify_function` `purity.rs:179-209`) | `apply_fn_memory_effect` (`axle_codegen_kernel/src/attr_plan.rs:298`, fed by `declare.rs:296`) | ✅ `InaccessibleMem`/`Unknown` ⇒ no attribute |
| `no_free` / `no_sync` | walker gated on `!observed_side_effect` (`purity.rs:204-206`); `no_free` also by `nofree.rs:127` | `AttrKind::Nofree`/`Nosync` (`declare.rs:290-293`) | ✅ default `false` = no attribute |
| intra-function purity — CSE | **predicate** `is_pure_arith_leaf` (NOT the table) | `cse/writes.rs:120-127` | ✅ every `Call` = impure (over-approximation) |
| intra-function purity — LICM | **the table** for a `Call`, the predicate otherwise | `licm/mod.rs:420` → `is_hoistable_call` `invariance.rs:293-305` | ✅ absent entry ⇒ not hoistable (`invariance.rs:301-305`) |
| purity of `native fn` | `CATALOG` keyed by symbol (`runtime_attrs/catalogue.rs:182`) **and** `native_purity` keyed on `link_name` (`purity.rs:171-177`), disjoint | `apply_if_readonly_query` (`runtime_attrs/plan.rs:78`, called from `declare.rs:357`) | ⚠️ manual (see F2) |
| `willreturn`/`mustprogress` | `termination` table (separate annex) | `declare.rs:296-304` | ✅ absent = no attribute |
| `nounwind` | every function (codegen policy; `may_throw_for` only places the poll) | `with_unwind` (`declare.rs:281-284`) | ✅ no unwinding edge exists under the polling model (`declare.rs:200-215`) |

`CallEffect` (`expr/call_effect.rs`) carries `tail_position` + `preserves_caller_locals` — **per-site** facts (they depend
on the arguments of *this* call), read off the node. Per-function purity is deliberately **absent** from `CallEffect` (doc
`call_effect.rs:9-12`: "putting them here would create a field with no reader and a future drift channel"). Good placement.

---

## Findings

### F1 — Purity is represented twice, and the two meet in LICM (S4, clarification)
`HirProgram::purity` (`program/hir_program.rs:179`) has three readers: codegen (`declare.rs:287`, via `read/function.rs:313-317`),
LICM (`licm/invariance.rs:320-326`) and `field_inline/scan.rs:130-136`. CSE stays on the single **shape predicate**
`HirExpr::is_pure_arith_leaf` (`expr/predicates.rs:192-197`) and counts every call as a write (`cse/writes.rs:120-127`).
LICM uses both: the predicate for ordinary expressions, the table for a `Call` (`licm/mod.rs:420`), which it hoists when
the entry says `MemoryEffect::None` and the function is not in `may_throw`. Consequence for the auditor: purity remains
represented **twice** (per-function table; per-expression predicate), but they are no longer watertight — a wrong `purity`
entry now moves code within sema, not only an LLVM attribute. Both still over-approximate towards impure (absent entry ⇒
not hoistable, `invariance.rs:305-313`).

### F2 — Native catalogue: a second producer of purity, a drift channel (S3)
The `native fn` (`@link_name`) have no analysed body, so `purity` is mute for most of them — except the libm operations,
which `native_purity` (`purity.rs:171-177`) now stamps on the sema side — and `with_purity` falls back on its
`let Some(info) else return` (`declare.rs:287-289`). The purity of the runtime readers comes from a hard-coded `CATALOG`
(`runtime_attrs/catalogue.rs:182`) consulted by `apply_if_readonly_query` (`runtime_attrs/plan.rs:78`), gated on `MemoryEffect::ReadOnly`, which
stamps `nounwind`/`nofree`/`willreturn`/`memory(read)`. It is the SSOT shared with `declare_runtime_fn` (CONV-005/007 OK on
the naming), but it is a **manual assertion**: the catalogue promises that `axle_string_byte_len` etc. are pure. If the
runtime implementation of a catalogued symbol gained a side effect (mutation of a global state, allocation) without being
removed from the catalogue, LLVM would CSE/hoist a really impure call → **silent miscompile**. The risk is proportional to
the maintenance discipline of the pair `.rs runtime ↔ CATALOG`. No watchdog ties the two — the only tests on `CATALOG`
check its internal consistency.
Each row now carries the runtime invariant it assumes (`runtime_attrs/catalogue.rs:182` and after). **Remaining:** a test that checks
that the catalogue's `readonly` symbols correspond to runtime functions without `static mut` / `alloc` (a heuristic).

### F4 — `purity` walker: exhaustive on the statement side, safe over-approximation on the expression side (S4)
`PurityWalker::visit_stmt` (`purity.rs:251-310`) is an **exhaustive match** whose catch-all arm is an explicit `|` list ending
with `HirStmtKind::Error` (`:305-306`): a new `HirStmtKind` therefore breaks the compilation instead of being silently
classified (CONV-003/028). `visit_expr` (`:311-345`) keeps the fall-back `observed_side_effect = true` (`:341`) for anything
that `is_pure_arith_leaf` / `is_read_only_expr` do not recognise: a new `HirExprKind` is therefore classified **impure** by
default (safe: never a false `memory(none)`).

### F5 — CONV-016 respected; no panic (info)
Table keyed by `HashMap<FunctionId, PurityInfo>`, read through `.get(&f.id)` with `f.id: FunctionId` — no cross-keying of
`HirNodeId`/`TypeId`. No `unwrap`/`panic!`/`unreachable!`/`TypeId::new(0)` in production in `purity.rs`, `analysis.rs`,
`declare.rs`.
`memory_effect_spec` (`hir_codegen/optimization/attrs/memory_effect.rs:28`) is total.

---

## Drift channels

| # | Channel | Mechanism | Severity | Mitigation |
|---|---|---|---|---|
| D1 | `purity` table ↔ predicate `is_pure_arith_leaf` | two notions of purity; coupled in LICM (`licm/mod.rs:420`), disjoint in CSE (`cse/writes.rs:129`) and DCE | S4 | both over-approximate towards impure (`invariance.rs:301-305`); no miscompile |
| D2 | native `CATALOG` ↔ runtime implementation | manual assertion of FFI purity keyed by symbol | S3 | shared SSOT, no watchdog for runtime↔catalogue consistency |
| D4 | `purity` table insert gated on `!= default` (`purity.rs:99`) | an impure function classifies at the default → never inserted → absent key | (safe) | guard `:99` + `.get() else return` (`declare.rs:287-289`); `nofree.rs:127` (through `purity.rs:130`) inserts by `.entry().or_default()` **without** passing the guard — harmless (`memory_effect` stays `Unknown`), but the invariant "an impure function is never inserted" no longer holds |

---

## Synthesis

- **S1/S2:** none. `memory_effect` is doubly conservative (classification towards `Unknown` + gated insert), keyed by
  `FunctionId`, packed verbatim. No codegen re-derivation.
- **S3:** **F2** the native catalogue is a second producer of purity, not coupled to the runtime (drift → miscompile if a
  symbol becomes impure).
- **S4:** **F1** the table with three readers (codegen, LICM, `field_inline`) and two writers; **F4** exhaustive walker on
  the statement side, conservative on the expression side.

**Verdict:** contract **respected** for the field `memory_effect` (sema decides, codegen packs, safe default). One real debt:
the parallel native catalogue (D2, to watch as a miscompile channel). Priority: document and test the consistency
catalogue ↔ runtime.

**Confidence:** high — table, `purity` pass, reading by LICM, non-reading by CSE, the codegen readers and both native
catalogues all traced on the code.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| The native purity catalogue is a manual assertion: no watchdog or test ties the `readonly` symbols to runtime bodies without side effects | Not finished | `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs/catalogue.rs` (`CATALOG`), `crates/4-runtime/axle_runtime/` | CONTRACT-PURITY-1 (`cleanup.md`) |
