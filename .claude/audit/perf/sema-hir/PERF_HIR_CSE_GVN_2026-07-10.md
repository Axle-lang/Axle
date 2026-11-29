# Perf HIR — CSE / GVN

> Last review: 2026-11-29

**Lens:** perf
**Scope:** `hir_passes/redundancy/cse/{mod.rs, key.rs, writes.rs}`

---

## Minting invariant — load-bearing

A `for-of` induction is bound to a phi, so `hir_builder` assigns it a `LocalId` **without** pushing a `HirLocal`: `f.locals` has holes. Every minting of a temporary therefore goes through `LocalMinter::for_function(f)` + `commit_to(f)` (`redundancy/cse/mod.rs:66,70`) — **never** `max(f.locals) + 1`, which would alias a live induction (the highest id may be that of an induction without a `HirLocal`), a silent miscompile at every opt level. `HirFunction::next_local_id` (`axle_hir/src/program/model/function.rs:172`) carries the counter. Locked by `compile_pass/optimize/cse_temp_does_not_alias_induction.axle` (and `cse_reassign_safe.axle`).

---

## Status per finding

| # | Finding | State |
|---|---|---|
| F3 | Redundant load elimination (`Key::Field`) | **BLOCKED** — prerequisite absent |
| F6 | Inter-block CSE / GVN (PRE) | **OPEN** — the dominator prerequisite now exists |

---

## Descent predicates

`trivial_leaf_children` (`axle_hir/src/expr/trivial_leaf.rs:28`) returns `Some(vec![])` for pure leaves — integer / float / bool / char literals, `LayoutQuery`, `Local` / `Param` / `SelfExpr` —, `Some(children)` for `Unary` / `ArithBinary` / `CmpBinary` / `BitBinary`, `None` for `Field` / `SafeField` / `Index` / `Call` / `Cast` / `TupleAccess` / `Deref` / `LogicBinary`. Two nodes are **not** leaves despite intuition: `StringLiteral` (`:56`) and `Prefetch` (`:32`) fall into the `None` arm. `is_read_only_expr` (`axle_hir/src/expr/predicates.rs:263`) accepts `Field` / `SafeField` / `Index` / `Deref` / `TupleAccess` / `Cast` (plus `ArrayLen`, `EnvCapture`, `LogicBinary`), and refuses `Call` and stores. Method calls are lowered to `Call` (there is no `MethodCall` variant).

The three correctness invariants: a pure-arithmetic candidate without `Div`/`Mod` (no trap is moved); operands stable over the block (the `writes` guard); no duplicated node is a `Call` (the `HirNodeId` contract).

---

## Missing prerequisites

**F3 (redundant load, `Key::Field`).** It requires a **disjointness** fact of aliasing, stamped by a `hir_analyses::*` pass (CONV-001, never derived inside the pass). **None exists.** Beware the false friend: `axle_hir/src/query/place_peel.rs` (`peel_transparent`, `:44`) carries no alias fact: it reduces a place to its canonical form by peeling Cast / AddrOf / Deref / value-block, for the drop / escape / reclaim cluster. It answers "the same place written another way", not "these two places are distinct". The only real disjointness fact remains `hir_passes/idioms/array_idioms/alias.rs` (`OriginMap`, `provably_distinct` at `:121`), local to arrays and not stamped as a program fact.

**F6 (inter-block PRE).** The dominance prerequisite is present: a dominator tree lives in `axle_sema_kernel/src/graph/dominators.rs` (plus `graph/dominance/{mod,frontier,loops,post}.rs`), already consumed by `hir_analyses/bounds/bounds_dom.rs` and `hir_analyses/bounds/bounds_redundancy/mod.rs`. The CFG and the dataflow are also widely wired: `hir_passes/concurrency/async_lowering/segments/mod.rs:33`, `hir_analyses/arithmetic/assume_utility/tested.rs:21`, `hir_analyses/bounds/relational/dataflow/flow.rs:21,357` (`forward_dataflow_widened`), `axle_hir_facts/src/call/{from_hir.rs:107, param_index.rs:136}`, and `drop_insertion`. What F6 lacks is the PRE work itself — expression liveness across block boundaries and placement of temporaries — not the dominance infrastructure.

---

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| F3 redundant field-load elimination | Not started (blocked on a stamped disjointness fact) | a `hir_analyses::*` pass stamping a disjointness fact, read by `redundancy/cse/` (`Key::Field`) | `optimisations.md` §7 (table row "CSE: redundant load elimination") |
| F6 inter-block CSE / GVN (PRE) | Not started | `redundancy/cse/`, on the dominator tree of `axle_sema_kernel/src/graph/` | `perf.md` §5.8 |
