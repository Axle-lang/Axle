**Statut** : section 2, B1 (le masque d'erreurs porte seul « peut lever »), B2 (les sites
terminaux recalculés après les réécritures, `tests/stamp_freshness.rs`) et B3 (le lint suit les
liants de motif) ont atterri. Reste B4, le passage au schéma 85 (`check: Stamped<…>`, le booléen
`may_throw` supprimé) : il touche aussi `drop_insertion/walk/inline_elements.rs` (un littéral
`HirIndexExpr`), une soixantaine de fixtures de test, le re-pin d'`ffi_symbols`, et des écrivains
que le tableau de provenance ci-dessous oublie (`access_grp/lvalue.rs`, `mem/collections.rs`,
`value_gestures/array_copy.rs`, `copy_source.rs`). Section 1 (§718 ligne 5c) est faite : A1 à A6 ont atterri, le résumé d'écriture est le seul décideur de « cet appel touche-t-il la mémoire de l'appelant ». Une sonde sur le corpus a montré que l'ancienne marche du hoist admettait à tort un appelé qui écrase un paramètre `mut` struct en entier ; le résumé le refuse.

# Design — §718 row 5c (one write summary) and the schema-bump bundle (§717-4, §718-3, §718-7)

Branch `fix/ledger-sweep`, tip `91479217e`. Read by reading; nothing was built or run.
Every `file:line` below was opened. Paths are relative to the repository root.

Two tracks, one global commit order (§3). Track A (5c) touches no serialised
shape. Track B carries the one `CURRENT_SCHEMA_VERSION` bump, 84 → 85.

---

## 1. §718 row 5c — "does this call touch the caller's memory"

### 1.1 Inventory

Role: **D** decides (or re-decides) the fact, **R** reads a stamp, **W** writes a stamp.

| # | Site | Role | What it answers today |
|---|---|---|---|
| 1 | `crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs:426-445` `preserves_caller_locals` | D | `Function` target: `!may_throw && every arg is_by_value_scalar`; `Builtin` / `VectorBuiltin` from their tables; `Method`, `TraitMethod`, `Constructor`, `Import`, `Indirect` → `false` |
| 2 | `call_effects.rs:403-404` | W | `call.effect.set_preserves_caller_locals(..)` — both runs (`call_effects`, `call_effects_post_fault`) |
| 3 | `call_effects.rs:421-425` | — | comment: purity cannot be read because `call_effects` runs before `purity`; the rerun keeps the blind rule |
| 4 | `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs:128-130` | R | clears the block caches when `false` |
| 5 | `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/graph/field_barrier.rs:63-68` `WriteFacts::proves_no_write` | D | resolved callee with `purity.memory_effect.writes_nothing() && no_free` |
| 6 | `field_barrier.rs:177-191` `call_hands_over_self` | D | barrier = `Indirect`, or not proven by row 5 and an arg is `self`/alias or a reference-typed bare binding |
| 7 | `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/run.rs:58,73,105` | R | clones `program.purity` into `RelationalInputs` for row 5 |
| 8 | `crates/2-sema/axle_sema/src/hir_analyses/effects/purity.rs:78-109` | D | `memory_effect` (flat whitelist: no branch, no loop) |
| 9 | `purity.rs:125-132` `raise_no_free`, called by `effects/nofree.rs:129` | W | `no_free` (call-graph taint) |
| 10 | `crates/2-sema/axle_sema/src/hir_analyses/loops/loop_bounds_hoist/stable_callees.rs:102-146` `StableCallees::derive` | D | least fixpoint (`grow_fixpoint`): body passes the region scan, stores only what row 12 admits, every callee stable |
| 11 | `stable_callees.rs:172-180` `returns_without_unwinding`, `:186-193` `purity_proven` | D/R | control gate (`!uses_arena && !f.may_throw && !may_throw_for && will_return`); purity bypass |
| 12 | `loop_bounds_hoist/callee_stores.rs:36-134` `stored_slots`, `names_class_object` | D | own binding / scalar into class-object field (slot reported) / scalar into array element; else refused |
| 13 | `loop_bounds_hoist/scan.rs:126-181` `visit_stmt` | D | the 13 release statements, `SuperCall`, `Synchronized` → relocator |
| 14 | `scan.rs:188-224` `visit_expr`, `:265-279` `runs_user_code` | D | `NodeEffect::{Construct, TaskRuntime, Release}` → relocator; a call judged through row 10 |
| 15 | `effects/nofree.rs:142-189` `LocalFree::visit_stmt` | D | the **same 13** release statements as row 13, spelled again |
| 16 | `bounds/relational/fault/fault_lower/write.rs:315-336` `is_pure` | — | not this question: "can this expression be dropped" (traps count); refuses every call. Stays. |
| 17 | `hir_passes/loops/licm/mod.rs:90-93`, `licm/invariance.rs:247-263` | — | not this question: hoisting a call needs its *reads* too, which is `purity`'s answer. Stays. |

Three strengths, not one answer five times:

| Strength | Who wants it | Today's source |
|---|---|---|
| writes nothing outside its frame, frees nothing | field barrier (row 5), call caches with a pointer argument (row 1, not reachable today) | `purity` — branch-free bodies only |
| stores scalars only, into named field slots or array elements; moves no buffer | hoist (rows 10-12) | its own walk |
| anything | everyone else | — |

### 1.2 The single decider

**One engine, one summary per function, read by the three consumers.** The summary
is a total enum on the node:

```rust
// crates/0-base/axle_hir/src/verdict/writes.rs  (re-exported as axle_hir::{CalleeWrites, FieldSlot})
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CalleeWrites {
    /// Stores nothing outside its own frame and releases nothing.
    Nothing,
    /// Stores only scalars: into these field slots of class objects, and into
    /// elements of array-typed places. Frees, reallocates and re-points nothing.
    ScalarStores { slots: BTreeSet<FieldSlot> },
    /// Anything, including "no summary": the default of an unstamped function.
    #[default]
    Anything,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FieldSlot { pub origin: TypeId, pub index: u32 }   // moved from loop_bounds_hoist/keys.rs:39-43
```

`CalleeWrites` carries three methods and no setter: `join(&self, &Self) -> Self`
(`#[must_use]`, the least upper bound: `Nothing` is the identity, slot sets union,
`Anything` absorbs), `is_nothing(&self) -> bool`, `stored_slots(&self) ->
Option<&BTreeSet<FieldSlot>>` (`None` for `Anything`, an empty set for `Nothing`).
`BTreeSet`, not `HashSet`, so the fingerprint's `Debug` rendering is stable
(`TypeId` already derives `Ord`, `crates/0-base/axle_hir/src/ids.rs:60-63`).

**The derivation lives in `axle_hir_facts`** (L2, membership rule 1-3 of
`crates/2-sema/axle_hir_facts/src/lib.rs:16-31`: it derives, decides nothing, and
two answers are a memory bug). **The fixpoint is the kernel's**:
`axle_sema_kernel::dataflow::propagate_joined`
(`crates/2-sema/axle_sema_kernel/src/dataflow/worklist/sets.rs:105-117`), the engine
`may_throw` already rides (`effects/may_throw.rs:179-189`). No new kernel engine:
the lattice is the caller's `join`, the kernel names no Axle type (R-09).

```rust
// crates/2-sema/axle_hir_facts/src/call/writes.rs
/// One summary per function, indexed by position in `program.functions`.
pub fn summarise(program: &HirProgram, traits: TraitPolicy<'_>)
    -> Result<Vec<CalleeWrites>, CfgError>
```

A free function on the model of `from_hir::build`
(`crates/2-sema/axle_hir_facts/src/call/from_hir.rs:102-106`, whose `//!` states
why that family is functions, not types). Its body, step by step:

1. `sites = from_hir::build(program, EdgeSemantics::EverySite, traits)?`.
2. `pinned[i]` = `program.purity[f].memory_effect.writes_nothing() && no_free`. A
   pinned node is seeded `Nothing` and **never receives** a label: `successors(n)`
   yields `preds[n]` filtered to `!pinned`. This is what guarantees the engine
   never answers below today's purity reading.
3. Seed of every other node, in this order:
   - not `is_source_body()` (native without the pin, `async`, template,
     unreached — `crates/0-base/axle_hir/src/program/model/function_methods.rs:193-195`)
     → `Anything`;
   - `f.uses_arena`, or `sites.unresolved[i]` non-empty → `Anything`;
   - else the body-local level, `BodyWrites::of(&f.body)` (below).
4. `labels = propagate_joined(n, CalleeWrites::Nothing, seeds, successors, CalleeWrites::join)`.
   Node positions throughout, never `FunctionId.0` (the hazard `nofree.rs:98-101` names).

**An unseeded node is the bug to avoid**: `propagate_joined`'s `bottom` is `Nothing`,
so every node the rules above do not cover must be seeded explicitly. Step 3 is
total by construction (its last arm is the walk).

`BodyWrites` (private `HirVisit` in `writes.rs`) is the hoist's two walks merged,
classification moved into `axle_hir`:

| Construct | Level |
|---|---|
| `stmt.kind.side_effect()` ∈ {`Releases`, `RunsBaseConstructor`, `Synchronizes`} | `Anything` |
| `expr.kind.effect()` ∈ {`Construct`, `TaskRuntime`, `Release`} | `Anything` |
| `Call` to `Builtin(id)` with `builtin_writes_caller_memory(id)`, `VectorBuiltin` with `op.has_side_effect()`, or `Constructor(_)` | `Anything` |
| any other `Call` | nothing here — the graph edge carries the callee's label |
| `Assign` / `Compound` / `IncDec` target, through `HirLValue::store_shape(stored)` | `OwnBinding` → nothing; `ScalarField(slot)` → `ScalarStores{slot}`; `ScalarElement` → `ScalarStores{}`; `Unbounded` → `Anything` |
| `NewArray` with `supersedes.is_some()` | `Anything` |
| everything else (reads, `AddrOf`, arithmetic, allocation without a constructor) | nothing |

New classifiers in `axle_hir` (methods, exhaustive, no wildcard):

| Method | File | Replaces |
|---|---|---|
| `HirStmtKind::side_effect(&self) -> StmtSideEffect` (`Releases` / `RunsBaseConstructor` / `Synchronizes` / `None`) | `crates/0-base/axle_hir/src/stmt/side_effect.rs` (twin of `expr/effect.rs`) | the lists at `scan.rs:134-156` and `nofree.rs:148-162` |
| `HirLValue::store_shape(&self, stored: Option<&HirType>) -> StoreShape` (`OwnBinding` / `ScalarField(FieldSlot)` / `ScalarElement` / `Unbounded`) | `crates/0-base/axle_hir/src/expr/store_shape.rs` | `callee_stores.rs:53-79` |
| `HirType::names_class_object(&self) -> bool` | `crates/0-base/axle_hir/src/ty/` beside the other type queries | `callee_stores.rs:86-119` |

### 1.3 Placement: on the node

**`HirFunction::writes_when_called: CalleeWrites`, `#[serde(skip)]`, door
`HirFunction::set_writes_when_called`.** Not a `HirProgram` table beside
`purity`.

- `lowering-stamps.md:110-114` is the rule: "the node the fact describes holds it;
  a program table holds only what is *about the program*". The summary is about
  one function.
- `HirFunction` is a lint-confined node struct
  (`crates/7-dev/axle_internal_lint/src/passes/hir_fields.rs:31`), so CONV-040 holds
  the single writer mechanically the day the setter exists.
- A node field travels with a copied function. Every copy happens before the
  analyses phase, so this costs nothing today and protects the day it does not.

`#[serde(skip)]`: a summary is proved against one compilation's bodies, exactly as
`escapes` (`function.rs:190-196`). No schema bump. The `size_of` canary moves
(`HirFunction`, and `HirFunctionExport` / `HirTraitMethodExport`, which embed it by
value) and is re-pinned without a bump, the case `ffi_symbols.rs:624-632` documents.

Readers hold `&mut` bodies while they read, so each lifts a **snapshot** first —
the pattern `call_effects.rs:39-43` already uses for `escapes`:

| Reader | Snapshot |
|---|---|
| relational (field barrier) | `writes_nothing: HashSet<FunctionId>` (replaces the `purity` clone, `run.rs:58,73`) |
| `call_effects_post_fault` | `writes_nothing: HashSet<FunctionId>` |
| `loop_bounds_hoist` | `StableCallees { slots: HashMap<FunctionId, BTreeSet<FieldSlot>> }` built from the field |

### 1.4 Place in the schedule

**Not before `call_effects`.** Two windows, one writer module, like `may_throw` /
`may_throw_post_fault` (`schedule.rs:46-51`, `schedule_bounds.rs:95-100`):

```
 error_numbering ─► may_throw ─► tail_call ─► call_effects ─► purity ─► … ─► arena_usage ─► nofree ─► …
 ─► template_body ─► realloc_idiom ─► callee_writes ─► relational ─► accessor_shape ─► fault_lower
 ─► accessor_coalesce ─► narrowing_roundtrip ─► may_throw_post_fault ─► tail_call_post_fault ─► call_effects_post_fault
 ─► … ─► trait_box_synth ─► … ─► field_inline ─► field_layout ─► shared_weak_usage ─► callee_writes_final ─► loop_bounds_hoist ─► …
```

| Row | Entry | Policy | Why there |
|---|---|---|---|
| `callee_writes` (new, `optional`) | `effects::callee_writes::before_dispatch` | `TraitPolicy::Opaque` | after `purity`, `nofree` (the pin reads both fields), `arena_usage`, `template_body` (`is_source_body`); before its first reader, `relational`. The trait rows are not final here (`trait_box_synth` runs later), so a trait call is `Anything` — the direction `nofree.rs:57-59` takes for the same reason. |
| `callee_writes_final` (new, `optional`) | `effects::callee_writes::after_dispatch` | `TraitPolicy::Expand(&TraitRows::of(program))` | after `trait_box_synth` (rows whole) and `field_inline`; immediately before `loop_bounds_hoist`, so the hoist sees exactly the bodies `StableCallees::derive` sees today inside `loop_bounds_hoist::run` (`run.rs:45`). |

Why not before `call_effects`: the pin needs `purity` and `nofree`, and the hoist
needs the dispatch rows; the first can only be had after `call_effects`, the second
only after `trait_box_synth`. Why the first `call_effects` run needs no special
case: every function's field still holds its default `Anything`, so the new rule
(§1.6) collapses to today's scalar rule.

`requires` (`Pipeline::try_new` checks them in every profile):

| Row | `requires` |
|---|---|
| `callee_writes` | `["purity", "arena_usage", "nofree", "template_body"]` |
| `callee_writes_final` | `["trait_box_synth", "field_inline", "template_body"]` |
| `relational` | `["range", "callee_writes", "index_signedness"]` (`purity` dropped: its one purity read was the barrier) |
| `call_effects_post_fault` | `["may_throw_post_fault", "tail_call_post_fault", "callee_writes"]` |
| `loop_bounds_hoist` | today's five plus `"callee_writes_final"` |

Both new rows are `PassTier::Optimise`: every reader lifts a conservative default
and an absent summary is `Anything`. They flip no `analyses_run` bit, the case the
`schedule.rs:37-39` doc names. CONV-037: `transform_independence.rs` and
`opt_floor_equivalence` hold the claim; no `Lower`/`Verify` row requires either.

### 1.5 Fact table

| Fact | Carrier | Single writer | Window | Freeze | Readers |
|---|---|---|---|---|---|
| what a call to `f` may write in caller-visible memory | `HirFunction::writes_when_called: CalleeWrites` (on node, `#[serde(skip)]`) | `hir_analyses::effects::callee_writes` through `set_writes_when_called`, derivation `axle_hir_facts::call::writes::summarise` | `callee_writes` (Opaque) then `callee_writes_final` (Expand); each overwrites every function | after `callee_writes_final`; no writer after | relational field barrier; `call_effects_post_fault`; `loop_bounds_hoist` |
| this call cannot disturb the caller's codegen caches | `CallEffect::preserves_caller_locals: bool` (unchanged, serialised, wire untouched) | `hir_analyses::effects::call_effects` through `set_preserves_caller_locals` | `call_effects`, then `call_effects_post_fault` | after `call_effects_post_fault` | codegen `expr/calls.rs:128` |
| which statements release or run code | `HirStmtKind::side_effect()` — a classifier, no carrier | — | — | — | `writes::BodyWrites`, `loop_bounds_hoist/scan.rs`, `effects/nofree.rs` |
| which store a callee makes | `HirLValue::store_shape()` — a classifier | — | — | — | `writes::BodyWrites` |

### 1.6 What each reader does with the level

| Reader | `Nothing` | `ScalarStores{slots}` | `Anything` |
|---|---|---|---|
| field barrier (`proves_no_write`) | lifts | keeps (a scalar store may be `self.cap = …`) | keeps |
| `preserves_caller_locals` | `Function`: true if `!throws`; `Method` resolved through `methods`: true if `!throws` | `Function`: today's scalar-arg rule only; `Method`: false | same as `ScalarStores` |
| hoist gate | admitted, no slot | admitted, slots filed with the region's writes | refused |

`preserves_caller_locals` becomes a method of `CallEffectPass` (CONV-041; it reads
four of the pass's tables):

```rust
fn preserves_caller_locals(&self, target: &HirCallTarget, args: &[HirExpr]) -> bool {
    match target {
        HirCallTarget::Function(id) => self.escapes_of(*id).is_empty()
            && (args.iter().all(|a| a.ty.is_by_value_scalar()) || self.writes_nothing.contains(id)),
        HirCallTarget::Method { class, method } => self.methods.get(&(*class, *method))
            .is_some_and(|id| self.escapes_of(*id).is_empty() && self.writes_nothing.contains(id)),
        HirCallTarget::Builtin(id) => !builtins::builtin_writes_caller_memory(*id),
        HirCallTarget::VectorBuiltin { op, .. } => !op.has_side_effect(),
        HirCallTarget::TraitMethod { .. } | HirCallTarget::Constructor(_)
        | HirCallTarget::Import(_) | HirCallTarget::Indirect(_) => false,
    }
}
```

Which way it runs: an id the program holds no mask for is `unnamed` (`call_effects.rs:166-171`),
so it refuses — stricter than today's `contains` on the set, never looser.

The hoist gate (`stable_callees.rs`, reduced to it):

```
admitted(f) = f.writes_when_called != Anything
              && ( purity_proven(f)                         // natives: termination holds no entry for them
                   || ( !f.may_throw() && termination[f].will_return ) )
```

`uses_arena` leaves the gate: the engine owns "an arena reset is a free". The
control facts are now asked of the **direct** callee only, where today every
transitive callee must pass them. That is sound and strictly wider:
`will_return` already gates callees (`schedule.rs:63-64`), and `may_throw` is what
*leaves* `f`, so a callee that catches its own callee's throw now joins. The test
in §1.8 states the widening.

### 1.7 Mutation map

```
 hir_builder / transforms            analyses phase
 ─────────────────────────           ───────────────────────────────────────────────────────────────
 every HirFunction built       ┌─►   callee_writes          owns &mut program; writes every function
 writes_when_called = Anything │     (set_writes_when_called), reads purity, uses_arena, bodies
   (Default)                   │
                               │     relational             snapshot writes_nothing ← borrows functions
                               │     call_effects_post_fault snapshot writes_nothing ← borrows functions
                               │
                               └─►   callee_writes_final    owns &mut program; overwrites every function
                                     loop_bounds_hoist      snapshot StableCallees  ← borrows functions
                                     ── frozen: no writer after this row ──
 codegen reads only CallEffect::preserves_caller_locals; it never sees writes_when_called.
```

`HirProgram::functions` stays append-only through `push_function` (CONV-027); the
engine mints no function and reads positions only.

### 1.8 Migration steps (each lands alone, corpus green)

| Step | Lands | Duplicate removed | Docs in the same commit |
|---|---|---|---|
| A1 | `axle_hir`: `verdict/writes.rs` (`CalleeWrites`, `FieldSlot`), `HirFunction::writes_when_called` + `set_writes_when_called` (door in `program/model/function_methods.rs`), fingerprint line in `program/fingerprint.rs` `hash_function_facts`, `StmtSideEffect`, `StoreShape`, `names_class_object`. `scan.rs` and `nofree.rs` call `side_effect()`; `keys.rs` uses `axle_hir::FieldSlot`. Canary re-pinned, no bump. | the second spelling of the 13 release statements (`nofree.rs:148-162` vs `scan.rs:134-156`) | `sema/analyses/lowering-stamps.md` (HirFunction stamp row) |
| A2 | `axle_hir_facts/src/call/writes.rs` `summarise` + unit tests; registered in `call/mod.rs`. No caller. | — | new page `.claude/docs/sema/analyses/effects/callee-writes.md`; `overview/kernels/dataflow.md` (one more `propagate_joined` consumer) |
| A3 | `hir_analyses/effects/callee_writes.rs` (`before_dispatch`, `after_dispatch`; on `Err` every function is set `Anything`), the two rows, `EXPECTED_ORDER` (`schedule.rs:403-470`). In-crate migration agreement test (old `StableCallees::derive` vs the new gate on the hoist samples). | — | `sema/pipeline/overview.md` (diagram at `:217-229`), `sema/analyses/effects.md` index |
| A4 | relational reads it: `WriteFacts { table, writes_nothing }`, `RelationalInputs.writes_nothing`, `requires` swap | the `writes_nothing() && no_free` reading at `field_barrier.rs:66-67` and the clone at `run.rs:73` | `sema/analyses/relational/dataflow.md`, `relational/invariants.md` (barrier lift) |
| A5 | `call_effects` reads it (§1.6); module doc `call_effects.rs:10-14` and the `:412-425` comment rewritten; `CallEffect::preserves_caller_locals` doc (`crates/0-base/axle_hir/src/expr/call_effect.rs:95-108`) | the purity-blind rule of row 3 | `sema/analyses/lowering-stamps/abi.md:230-246` (the rule), and its stale Limits row `:260` (the setter exists, `call_effect.rs:224`) |
| A6 | hoist reads it: `StableCallees::derive` + `Body::of` + `grow_fixpoint` deleted, gate of §1.6; `callee_stores.rs` deleted; A3's migration test deleted with the code it compared; **ledger §718 row 5c deleted** | the hoist's own body walk (`callee_stores.rs`, `stable_callees.rs:149-168`) | `sema/analyses/effects/stable-callees.md` (clauses 3-6 now "the summary", stored on the node, a pass row), `effects/purity.md` cross-reference |

### 1.9 Tests seen red

| Test | Where | Red when |
|---|---|---|
| a loop body writing only its locals is `Nothing` | `axle_hir_facts/src/call/writes.rs` tests, front end through `test_support::analyze_code` | the walk refuses a branch or a loop |
| scalar field store → `ScalarStores{slot}`; array-valued field store, `Deref` store, raw-pointer field store, `realloc` supersession → `Anything` (the five refusals of `callee_stores.rs:205-377`, moved) | same | a refusal arm removed |
| slots accumulate up a chain; a freeing callee makes its caller `Anything`; an arena callee taints its caller | same | `join` or the graph edge dropped |
| an `async` body, a template, an unreached function, an unpinned native are `Anything` | same | a node left unseeded (reads `Nothing`, the bottom) |
| a trait call: `Opaque` → `Anything`; `Expand` with rows → the join of the rows | same | the policy ignored |
| a purity-pinned native caller stays `Nothing` | same | the pin not applied |
| corpus: purity `writes_nothing && no_free` ⇒ `Nothing`; floor ≥ 1 function `Nothing` and not purity-proven, ≥ 1 `ScalarStores` | new `crates/2-sema/axle_sema/tests/callee_writes_agreement.rs`, shaped like `tests/arena_stamp_agreement.rs` | the pin dropped (first assertion); a vacuous engine (floor) |
| `preserves_caller_locals` is `true` on `len_of(arr)` where `len_of` loops and writes only locals; `false` on its twin that stores `a[0] = 1` | `call_effects.rs` tests (`analyze_code`) | before A5 |
| a guard survives a call `helper(self)` where `helper` loops reading only: now elided; twin `helper` storing `self.len = 0` keeps it | relational tests (`src/tests/relational_consume.rs`) | before A4 |
| a callee that catches its callee's raise and stores nothing is hoisted; twin that lets it out keeps the guard | `src/tests/loop_hoist_purity.rs` | before A6 |
| existing hoist samples stay green | `tests/samples/compile_pass/optimize/loop_hoist_callee_stores.axle`, `loop_hoist_method_call_writes_keeps_guard.axle`, `loop_hoist_trait_method_call*.axle`, `axle_cli/tests/integration/loop_hoist_method_call_ir.rs` | a regression in A6 |

---

## 2. The schema-bump bundle — §717 row 4, §718 row 3, §718 row 7

### 2.1 Inventory — "may this function raise"

There are **three** carriers, not two: the mask is the third.

| # | Site | Role |
|---|---|---|
| 1 | `crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs:65-206` `compute` | D (rows `may_throw`, `may_throw_post_fault`; snapshots in `hir_passes/branch_outline/pass.rs:21`, `hir_passes/loops/licm/mod.rs:91`) |
| 2 | `may_throw.rs:82-86` (graph error) and `:195-205` (one loop) | W: `set_may_throw`, `set_escapes`, `set_may_throw_table` |
| 3 | `crates/0-base/axle_hir/src/program/model/function.rs:176-188` `may_throw: bool` | carrier, **serialised** (`#[serde(default)]`) |
| 4 | `function.rs:190-196` `escapes: ErrorMask` | carrier, `#[serde(skip)]`; the bool is `!escapes.is_empty()` by construction (`may_throw.rs:197-199`) |
| 5 | `crates/0-base/axle_hir/src/program/hir_program.rs:139-149` `may_throw: HashSet<FunctionId>` | carrier, not serialised |
| 6 | doors: `function_methods.rs:234-238` `set_escapes`, `:254-258` `set_may_throw`; `program/fact_doors.rs:142-145` `set_may_throw_table`; `program/query/queries.rs:34-48` `may_throw_for` | — |
| 7 | bool readers: `memory/ctor_init.rs:79`; `branch_outline/pass.rs:57`; `branch_outline/region.rs:215`; `loops/loop_bounds_hoist/stable_callees.rs:174`; `pretty/hir_dump/mod.rs:259`; codegen `hir_codegen/read/function.rs:226-230`; `crates/7-dev/axle_mcp/src/introspect/hir.rs:145` | R |
| 8 | set readers: `effects/call_effects.rs:51,403,433`; `licm/mod.rs:93` → `licm/invariance.rs:263`; `stable_callees.rs:175`; codegen `read/function.rs:251-253` (through `may_throw_for`) | R |
| 9 | mask readers: `call_effects.rs:39-43`; `effects/failure_record.rs` | R |
| 10 | fingerprint: `program/fingerprint.rs:107,178` (set), `:274,333` (bool), `:304` (`escapes: _`), test `:585-590` | — |
| 11 | tests that write a carrier: `may_throw.rs:1019,1380-1391` (agreement), `ctor_init.rs:391,412`, `stable_callees.rs:491,619,623,702`, codegen `alloc/heap.rs:541`, `concurrency/tests.rs:438`, `exceptions/tests.rs:489,597,657` | — |
| 12 | prose naming the bool as the canonical example: `.claude/rules/CONVENTIONS.md` CONV-026 and CONV-040; `.claude/docs/sema/analyses/lowering-stamps.md:77,107`; lint `confine/table.rs:46,53,262`; `crates/0-base/axle_hir/README.md:76` | — |

### 2.2 Inventory — "which system proved this bounds guard away"

| # | Site | Role |
|---|---|---|
| 1 | `crates/0-base/axle_hir/src/expr/signedness.rs:30-53` `BoundsCheckPolicy`; `:64-66` `elide(&mut self)`; `:72-84` `after` | carrier and its value door |
| 2 | `program/model/analysis_doors.rs:144-146` `HirIndexExpr::set_check`; `:236-240` `HirLValue::set_index_check` | node doors |
| 3 | analysis writers: `bounds/range/place.rs:86`; `bounds/bounds_dom/sig.rs:150`; `bounds/bounds_redundancy/spine.rs:111`; `bounds/relational/graph/cfg/expr.rs:208`; `bounds/relational/fault/fault_lower/write.rs:388`; `loops/loop_bounds_hoist/groups.rs:352` — all `check.elide()` on a **pattern-bound** `&mut BoundsCheckPolicy`; `groups.rs:328` uses `set_check` | W |
| 4 | construction writers: `hir_builder/bounds/mod.rs:159,171` (Elided), `:163,174,178,180` (Checked); `hir_builder/expr/dispatch/calls/intrinsics/unchecked_index.rs:144,177` (Waived); `hir_builder/expr/mem/array_buf_binding.rs:181`; `hir_builder/stmt/release_slot.rs:116`; `hir_passes/loops/gather_prefetch/mod.rs:239,263`; `hir_passes/memory/ptr_offset.rs:153` (Waived) | W |
| 5 | readers: codegen `hir_codegen/mem/index/gep.rs`, and the rest — the ledger counts ~240 | R |
| 6 | the lint: `axle_internal_lint/src/passes/hir_fields.rs:31` (`NODE_STRUCTS` = `HirLocal`, `HirParameter`, `HirFunction`), `:57-100` (facts from `set_*`); `passes/confine/walk.rs:197-231` (handles), `:233-259` (write = `ExprAssign` on a handle's field); `confine/table.rs:251-265` (the row) | gate |

Two gaps, not one: `HirIndexExpr` and `HirLValue` are not in `NODE_STRUCTS`, and a
binding introduced by a pattern (`HirExprKind::Index(i)`, `HirLValue::Index { check, .. }`)
is never a handle.

### 2.3 Inventory — facts computed before the analyses-phase rewrites

| Fact | Computed at | Reads pre-rewrite… | Direction of a stale answer |
|---|---|---|---|
| `ctor_inits_all` | `memory/ctor_init.rs:79` (row `ctor_init`, `schedule.rs:79-84`) | `f.may_throw` | pre ⊇ post, so a stale "throws" keeps a memset: conservative |
| `requires_zero_init` | `zero_init` (`schedule.rs:86-91`) | `ctor_inits_all` | same |
| `cold_functions` | `effects/cold_fn.rs:50-58` | **not `may_throw`**: a syntactic `throw` (`cold_fn.rs:31-34`) | advisory layout hint |
| `no_free` | `effects/nofree.rs:56-130` | **not `may_throw`**: pre-rewrite bodies | a rewrite that added a free would be a miscompile |
| `tail_call_sites` → `tail_position` | `tail_call` row, projected at `call_effects.rs:400-402` | node ids before four rewrites | a re-minted call loses `tail`. And `:400-402` only ever sets `Tail`: the rerun never clears one |

Correction to the ledger line: `cold_fn` and `nofree` do not read `may_throw`; they
are in row 7 because they are computed before the rewrites.

### 2.4 Decisions

**§717 row 4 — one carrier: `HirFunction::escapes`.** The bool and the program set
both go. `may-throw.md:29-34` already calls them "the mask's shadow" and its Limits
row (`:210`) says "retire both once every reader reads the mask". This reverses the
2026-09-30 HIR-10 verdict ("the table stays"), which predates `escapes`; the page
outranks it and the mask is the richer, node-held fact (`lowering-stamps.md:110-114`).

| Door | Form |
|---|---|
| `HirFunction::may_throw(&self) -> bool` | `!self.escapes.is_empty()` — a derived query, not a read door over a field |
| `HirProgram::may_throw_for(&self, id) -> bool` | `self.try_function(id).filter(|f| f.id == id).is_some_and(HirFunction::may_throw)` — same signature, so codegen `read/function.rs:251-253` does not change |

`lowering-stamps.md:107` ("`f.may_throw`, never `f.may_throw()`") is reworded: a
read door over a `pub` field guards nothing; a method that **projects another
field** is a query and is how a projection is read (`CallEffect::never_returns`,
`call_effect.rs:251-254`, is the precedent).

**§718 row 3 — `check: Stamped<BoundsCheckPolicy>`, one door per node shape, the
verdict carries the prover.** On the node: an index travels with every clone
(`fault_lower` re-mints with `refresh_subtree_ids`, `write.rs:391`), which is why a
`HirNodeId` table is out. `Stamped` is the compact form (two `u8`-shaped enums,
`stamp/mod.rs:30-33`); nothing is boxed.

```rust
impl HirIndexExpr { pub fn set_check(&mut self, verdict: Stamped<BoundsCheckPolicy>) }
impl HirLValue    { pub fn set_index_check(&mut self, verdict: Stamped<BoundsCheckPolicy>) } // no-op off `Index`
impl Stamped<BoundsCheckPolicy> {
    /// The stamp after `verdict` is concluded: replaced whole when the policy
    /// moves (`after`), kept — provenance included — when it does not. The first
    /// proof that elides a guard is the one recorded.
    #[must_use] pub fn concluded(self, verdict: Self) -> Self
}
```

`BoundsCheckPolicy::elide` is **deleted**, so a pattern-bound `&mut` policy has no
mutator left. The four helpers that today take `check: &mut BoundsCheckPolicy`
(`range/place.rs:67-72` `maybe_elide`, the `bounds_dom/sig.rs` walk, `spine.rs`,
`relational/graph/cfg/expr.rs`) **return** `#[must_use] Option<Stamped<BoundsCheckPolicy>>`,
and their expression arm and lvalue arm apply it through the node door. Reads are
`x.check.value` everywhere (one form for a field and a pattern binding).

Provenance per writer — chosen from the `Reason` each writer's journal note already
names where one exists:

| Writer | `by` | `why` |
|---|---|---|
| `hir_builder/bounds/mod.rs:159` | `Lowering` | `SymbolicLengthGuard` |
| `hir_builder/bounds/mod.rs:171` | `Lowering` | `StaticRangeBelowLength` |
| every `Checked` at lowering | `Stamped::conservative(Checked)` | — |
| `unchecked_index.rs:144,177`, `ptr_offset.rs:153` (Waived) | `Lowering` | `AuthorWaived` (**new**) |
| `array_buf_binding.rs:181`, `release_slot.rs:116`, `gather_prefetch/mod.rs:239,263` | `Lowering` | `SynthesisedInBounds` (**new**) |
| `range/place.rs:86` | `Range` | `StaticRangeBelowLength` (its note, `:89`) |
| `bounds_dom/sig.rs:150` | `BoundsDom` | `DominatingGuard` (its note, `:153`) |
| `bounds_redundancy/spine.rs:111` | `BoundsRedundancy` | `DominatingGuard` |
| `relational/graph/cfg/expr.rs:208` | `Relational` | `RelationalUpperAndLower` |
| `fault_lower/write.rs:388` | `FaultLower` (**new**) | `RelationalUpperAndLower` |
| `loop_bounds_hoist/groups.rs:328,352` | `LoopBoundsHoist` | `HoistedPrecheck` |
| codegen test literals | `Lowering` | `SynthesisedInBounds` |

Wire vocabulary added, all **appended** (bincode writes a variant index,
`reason.rs:167-169`): `PassId::FaultLower` after `IntrinsicContract`
(`stamp/pass.rs:69`); `Reason::AuthorWaived`, `Reason::SynthesisedInBounds` after
`AliasHeldBySource` (`stamp/reason.rs:185`).

**The lint follows pattern bindings** (`fact-write-outside-setter`, CONV-040):

1. **Subject.** `stamped_fact_names` (`hir_fields.rs:57`) also reads the setters of
   two payload types, `PAYLOAD_STRUCTS = ["HirIndexExpr", "HirLValue"]`, kept apart
   from `NODE_STRUCTS` (which the two read rules and `emit-state-mirror` share).
   On an enum, a setter `set_<variant_snake>_<field>` declares `<field>` of that
   variant when the enum declares the variant: `set_index_check` → `check`,
   `set_index_len_source` → `len_source`, `set_index_idx_signedness` → `idx_signedness`.
2. **Payload handles.** A tuple-struct pattern on an `axle_hir` enum variant whose
   single field's type is a `PAYLOAD_STRUCTS` type (`HirExprKind::Index(i)`) binds
   `i` as a handle — derived from the enum declarations read out of `axle_hir`,
   not listed (the `hir_fields.rs:1-13` doctrine). `i.check = …` is then caught by
   the existing field-write arm (`walk.rs:249-256`).
3. **Place handles.** A struct pattern on a `PAYLOAD_STRUCTS` enum variant binds
   each subject field it names (`check`, or `check: c`) as a place handle for that
   field. A new arm in `visit_expr_assign` reports `*c = …` when `c` is one.
4. Door unchanged: `axle_hir/src/program/model/` (both setters sit in
   `analysis_doors.rs`).

**§718 row 7 — one recompute, two agreement tests, one documented advisory.**

| Fact | Decision |
|---|---|
| `tail_position` | **recompute**: a new `optional` row `tail_call_post_fault` (`tail_call::compute`, `requires = ["fault_lower", "accessor_coalesce", "narrowing_roundtrip"]`, flips `tail_call`) before `call_effects_post_fault`; `call_effects` stamps **both** ways (`set_tail_position(if contains { Tail } else { No })`), so the rerun's projection equals the fresh set |
| `ctor_inits_all`, `requires_zero_init` | **agreement test**: `ctor_inits_all ⇒ !may_throw()` on the final program. Both rows are `Lower`; a post-fault recompute would need `Optimise` reruns, and the stale direction is the conservative one |
| `no_free` | **agreement test**: a function `purity` stamps `no_free` holds no `StmtSideEffect::Releases` statement, no `NodeEffect::Release` node, and is not `uses_arena`, in its final body |
| `cold_functions` | no test: advisory (`cold_fn.rs:28-29`); the page says so and the ledger line drops it |

### 2.5 Fact table

| Fact | Carrier | Single writer | Window | Freeze | Readers |
|---|---|---|---|---|---|
| which classes can leave `f` | `HirFunction::escapes: ErrorMask` (node, `#[serde(skip)]`) | `hir_analyses::effects::may_throw::compute` through `set_escapes` | rows `may_throw`, `may_throw_post_fault`; pre-phase snapshots in `branch_outline`, `licm` | after `may_throw_post_fault` (after `may_throw` when the optional rerun is skipped) | `call_effects`, `failure_record`, and every reader below through the two doors |
| may `f` raise at all | **none stored** — `HirFunction::may_throw()` / `HirProgram::may_throw_for(id)`, computed from `escapes` on each read | none (a projection) | — | follows `escapes` | `ctor_init`, `branch_outline` (×2), `licm` (local snapshot set), `call_effects`, hoist gate, `hir_dump`, `axle_mcp`, codegen `read::function::{body_may_throw, may_throw}` |
| bounds verdict and its prover | `HirIndexExpr::check`, `HirLValue::Index::check`: `Stamped<BoundsCheckPolicy>` (node, serialised) | one door per shape (`set_check` / `set_index_check`), protocol in `Stamped::concluded`; callers listed in §2.4 | lowering → transforms (`ptr_offset`, `gather_prefetch`) → `range` … `loop_bounds_hoist` | after `loop_bounds_hoist`; monotone (`Checked` → `Elided` only), first prover recorded | codegen `mem/index`, every sema reader (`x.check.value`), `hir_dump`, fingerprint |
| a call is in tail position | `CallEffect::tail_position` (node); bridge `HirProgram::tail_call_sites` | `tail_call::compute` (set), `call_effects` (node) | `tail_call` → `call_effects`; `tail_call_post_fault` → `call_effects_post_fault` | after `call_effects_post_fault` | codegen `lower_llvm_call` |

The bounds row has several callers through one door, and that is deliberate, not a
second writer: the lattice is monotone, `concluded` holds the protocol, and the
record of which caller won is the fact. It is the `Stamped<DivGuard>` model
(`verdict/div.rs:33`) and the "door carries the protocol between writers" rule of
`lowering-stamps.md:82-85`.

### 2.6 What v85 changes on the wire

```
 HirFunction (positional bincode, embedded by generic_body / default_body)
   … fp_mode │ may_throw: bool │ returns_owned_string │ returns_fresh_alloc │ uses_arena │ …
   … fp_mode │                   returns_owned_string │ returns_fresh_alloc │ uses_arena │ …   ◄ v85

 HirIndexExpr, HirLValue::Index
   … idx_signedness │ check: policy │ len_source │ bytes
   … idx_signedness │ check: policy · PassId · Reason │ len_source │ bytes               ◄ v85

 PassId  … IntrinsicContract │ FaultLower                                                  ◄ appended
 Reason  … AliasHeldBySource │ AuthorWaived │ SynthesisedInBounds                         ◄ appended
```

The entry, verbatim, for `crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md`:

> ## 85 — a function's raise verdict is its mask alone, and a bounds verdict names its prover
>
> **What changed:** `HirFunction` loses `may_throw: bool`, between `fp_mode` and
> `returns_owned_string`; the fact is `escapes`, which is not serialised.
> `HirIndexExpr::check` and `HirLValue::Index`'s `check` become
> `Stamped<BoundsCheckPolicy>`. `PassId` gains `FaultLower` after `IntrinsicContract`,
> and `Reason` gains `AuthorWaived` and `SynthesisedInBounds` after `AliasHeldBySource`.
>
> **Why the bytes move:** a removed positional field moves every later field of every
> carried function one position up. Every index access in a carried body gains two
> variant indices after its policy. The appended variants keep the existing indices,
> but a new blob names indices an old reader does not know.
>
> **What the mis-decode would have cost:** read by the new compiler, a stale blob hands
> the old `may_throw` byte to `returns_owned_string`, so a carried function that may
> raise is read as returning a string its caller owns — a free of a borrowed buffer.
> Every carried index would read its neighbour's bytes as its provenance.
>
> **Snapshot:** `EXPECTED_ENCODED` `HirFunction` 75 → 74 (a bincode `bool` is one
> byte). `size_of` entries as the canary reports.

Re-pin in `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs`: `PINNED_SCHEMA_VERSION`
84 → 85 (`:559`), `EXPECTED` (`:606-623`) as measured, `EXPECTED_ENCODED`
(`:663`) `("HirFunction", 74)`, `CallEffect` unchanged at 4. The stdlib blob is
re-embedded by rebuilding `axle_stdlib` then `axle_cli` (guard).

### 2.7 Migration steps

| Step | Lands | Wire | Duplicate removed | Docs / ledger in the same commit |
|---|---|---|---|---|
| B1 | `HirFunction::may_throw()` and the mask-backed `may_throw_for`; every reader of §2.1 rows 7-8 onto them; `licm` builds its local `throwing` set from the method; `call_effects` reads `escapes_of`; `HirProgram::may_throw` + `set_may_throw_table` + fingerprint `:107,178` deleted; tests of row 11 move to `set_escapes(ErrorMask::unnamed())`. The bool stays, still written, read by nobody but the `may_throw.rs` mirror test. | none (`HirProgram` is not serialised) | the program set | `effects/may-throw.md` (one carrier, two doors), `lowering-stamps.md:107`, `transforms/licm.md`, `transforms/branch-outline.md`, `codegen/lowering/exceptions.md`, `axle_hir/README.md:76` |
| B2 | §718-7: `tail_call_post_fault` row, two-way `set_tail_position`, `EXPECTED_ORDER`; `crates/2-sema/axle_sema/tests/stamp_freshness.rs` (§2.8). **Ledger §718 row 7 deleted.** | none | the stale projection | `sema/pipeline/overview.md`, `analyses/tail-call-inline.md`, `effects/cold-fn.md` (advisory, unrechecked by design) |
| B3 | lint: `PAYLOAD_STRUCTS`, variant-prefix facts, payload and place handles, fixtures; any bare write it surfaces fixed here | none | — | CONV-040's Enforcement line; `lowering-stamps.md:94-95` (payload structs now lint-confined) |
| B4 | **the bump.** `HirFunction::may_throw` + `set_may_throw` deleted (fingerprint hashes `!escapes.is_empty()` instead, `:274,304,333`); `Stamped<BoundsCheckPolicy>`; the two doors; `concluded`; `elide` deleted; the four helpers return verdicts; §2.4 provenance at every writer; three appended variants; ~240 readers to `.value`; `hir_dump` renders `Stamped::provenance()`; `decision/fields.rs` renders `check` through `stamped(..)`; v85 entry; re-pin. **Ledger: §717 row 4, §718 row 3, `cleanup.md` HIR-10 deleted; §718 deleted with its README row once A6 and B2 have landed.** | v85 | the bool; the bare `check` | `METADATA_VERSIONS.md`; CONVENTIONS CONV-026 (drop `may_throw` from the list) and CONV-040 (✅ becomes `HirFunction::uses_arena` / `set_uses_arena`, `hir_analyses::arena_usage`; ❌ `f.uses_arena = true`); `lowering-stamps.md:77`; lint remedy `confine/table.rs:262` and comments `:46,53`; `sema/analyses/value-range.md`, `typing/bounds-analysis.md`, `lowering-stamps/bounds-and-length.md` (the verdict names its prover) |

B4 is large because the wire allows only one bump: every serialised change waits for
it, and every wire-neutral change lands before it.

### 2.8 Tests seen red

| Test | Where | Seen red by |
|---|---|---|
| `may_throw_for` and `may_throw()` agree with `escapes` on a real program (replaces `may_throw.rs:1019`) | `effects/may_throw.rs` tests | flipping one door to the old set |
| `ctor_inits_all ⇒ !may_throw()` over the corpus; floor ≥ 1 constructor with `may_throw()` true whose body writes every field | `crates/2-sema/axle_sema/tests/stamp_freshness.rs` | dropping the `!f.may_throw` guard at `ctor_init.rs:79`. If no corpus constructor meets the floor, add `tests/samples/compile_pass/exceptions/ctor_raises_before_writing_every_field.axle` (the `Risky` shape of `call_effects.rs:737-742`, with an `EXPECTED_EXIT`) |
| `no_free` ⇒ no release statement, no release node, not `uses_arena`, in the final body; floor ≥ 1 `no_free` function | same file | stamping `no_free` on every function in `nofree::run` |
| every call stamped `Tail` is in the final `tail_call_sites`; floor ≥ 1 | in-crate, `effects/call_effects.rs` tests, front end | removing the `No` arm of the two-way stamp |
| the extended lint reports `i.check = …` (payload handle) and `*check = …` (place handle), not `i.set_check(…)` nor a `check` local of another type | `crates/7-dev/axle_internal_lint/tests/passes.rs`, beside `STAMPED_FUNCTION` (`:3014`) | before B3 |
| `concluded`: a second elision keeps the first prover; `Waived` never moves; `Checked` takes the verdict | `axle_hir/src/expr/signedness.rs` tests (replace `:367,374`) | making `concluded` replace unconditionally |
| each elision system stamps its own `PassId` on its probe | `hir_analyses/bounds/mod.rs` adversarial tests (C5 of the audit) | swapping one writer's `PassId` |
| a `Stamped<BoundsCheckPolicy>` survives the metadata codec | `axle_hir` round-trip test, the shape of `function.rs:424-430` | `#[serde(skip)]` on the field |
| the size and encoded-length canary | `ffi_symbols.rs:544` | red until re-pinned: that is its job |

---

## 3. One global order

```
 B1  may_throw onto the mask           (wire-neutral)  ─┐
 B2  §718-7 freshness                  (wire-neutral)   │  call_effects.rs edited by B1, B2, A5:
 A1  vocabulary + classifiers          (canary re-pin)  │  each lands on the previous one
 A2  engine                                             │
 A3  rows                                               │
 A4  field barrier                                      │
 A5  preserves_caller_locals                            │
 A6  hoist; ledger 5c deleted                          ─┘
 B3  lint follows pattern bindings     (wire-neutral)
 B4  THE BUMP v85                      (CURRENT_SCHEMA_VERSION 84 → 85)
```

Every step is one `@guard` run of the definition of done at its end; B4 adds the
stdlib rebuild and the `--ignored` sweeps.

### 3.1 Collision with the agent editing `read/function.rs` and `alloc/heap.rs`

| Line | This plan | Effect on their work |
|---|---|---|
| `crates/3-codegen/axle_codegen/src/hir_codegen/read/function.rs:226-230` `body_may_throw` | B1: `f.may_throw` → `f.may_throw()` | one-line conflict if they touch the reader |
| `read/function.rs:251-253` `may_throw` | unchanged: `may_throw_for` keeps its signature | none |
| `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/heap.rs:541` (test) | B1: `hir.set_may_throw_table(..)` → `set_escapes(ErrorMask::unnamed())` on the constructor | conflict in the test fixture |
| any new read they add | must go through `read::function::may_throw(cg, id)` or `body_may_throw(f)`; a bare `f.may_throw` breaks at B4 (by design) | — |

Land B1 after their change, and rebase their new test fixtures onto `set_escapes`.

## Open questions

- **Size.** Whether `HirExpr` / `HirStmt` grow with `Stamped` on `check`: two bytes expected to
  fit in padding, not computed; the shape canary decides.
- **Corpus floor.** Whether a corpus constructor both may raise and writes every field; if none
  does, B2 adds the named sample.
- **Lint findings.** B3 may surface bare writes of `len_source` or `idx_signedness`, fixed in
  the same commit; their number is unknown.
- **Scalar-argument rule.** `preserves_caller_locals` keeps the caches across a call whose
  arguments are scalars; that holds only if no frame-local handle is reachable through a
  global. Not proved here, and no repro found: a program that publishes a local's handle in a
  global and calls a scalar-argument callee writing through it would be the test.
