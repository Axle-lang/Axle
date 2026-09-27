# Relational bounds-check elision — `hir_analyses/relational/`

A read-only guard-elision analysis that reasons **between variables**, where
[`value-range`](value-range.md)'s per-value interpreter and the lowering-time
[`bounds`](../typing/bounds-analysis.md) inference reason against **constants**.
It stamps `BoundsCheckPolicy::Elided` on an `arr[i]` whose index a chain of
difference relations proves within `[0, len(arr))`, and codegen reads the field
exactly as for `range` — *sema decides, codegen transcribes* (CONV-001). It only
ever upgrades a still-`Checked` access; an un-run pass leaves every guard intact.

Runs after `range` / `bounds_dom` / `bounds_redundancy` in the schedule (see
[`lowering-stamps.md`](lowering-stamps.md)), so it is the last, most powerful
tier: what the cheaper passes could not fold, it composes.

## What it closes that the others cannot

- **Transitive chains** — an outer guard `if (n <= a.length)` and a loop guard
  `i < n` compose to `i < a.length` on a *runtime-length* `a` (`range` only
  bounds against a compile-time `N`).
- **Merges** — where *both* arms of a branch establish `size < cap` (the
  grow-capacity staircase), `size < cap` survives the merge.
- **Variable AND-masks** — `arr[i & self.mask]` against a runtime buffer, where
  `bounds::infer` handles only a *constant* `a & C`.
- **Container class invariants** — the SwissTable `self.keys[h & self.mask]`,
  which rests on a non-local `mask == cap - 1 ∧ keys.length == cap ∧ cap >= 1`
  spanning the constructor, the grow method, and the accessor.

---

## Pages

| Page | Covers |
|---|---|
| [domain.md](relational/domain.md) | The sparse difference-bound kernel, the Axle→kernel vocabulary mapping (`Term`, `KeyMap`, `decompose`), and the kernel's primitive transfers |
| [dataflow.md](relational/dataflow.md) | The CFG, forward must-dataflow transfer, `close_fields` / `close_masks` / `close_selections` / `close_products`, the fault-elision bridge, and width stamping |
| [invariants.md](relational/invariants.md) | Class-invariant inference and verification, the positivity tier for container grow methods, the `ArrayList` grow transfer, and soundness discipline |
| [interprocedural.md](relational/interprocedural.md) | Entry facts, the dijkstra wall that motivated the whole-program fixpoint, and what the co-inductive engine proved |
| [limits.md](relational/limits.md) | Measured corpus gaps — where composition succeeds but the local engine cannot, what requires data invariants, and why an alias oracle does not pay here |

---

## Files & tests

| File | Role |
|---|---|
| `axle_sema_kernel/src/relational/{mod,tests}.rs` | the difference-bound domain (L0) + its unit/property tests |
| `relational/mod.rs` | entry `run`, `solve` (access elision), invariant assembly |
| `relational/flow.rs` | the forward-dataflow engine — `run_dataflow` + transfer, meet/widen, `node_kills`, `in_state`, `converged_out`, the `cs >= 0` floor |
| `relational/terms.rs` | `Term` (incl. `PlaceField`/`ContainerSize`) / `Rel` / `KeyMap` (the vocabulary) |
| `relational/decompose.rs` | HIR condition → difference constraints (`operand_affine`, `decompose`, `to_edge`) — the policy split out of `terms.rs` |
| `relational/cfg.rs` | structured-HIR → constraint-CFG; the construction-seed for local invariants |
| `relational/{extract,record,seed,nonneg}.rs` | shape extraction, access records, assign seeds, nonneg fixpoint |
| `relational/consume.rs` | Stage 2 seeding + `close_masks` |
| `relational/invariant.rs` | class-invariant inference + assume-guarantee verify |
| `relational/positivity.rs` | interprocedural `cap >= 1` (write path), gated on `is_private` |
| `relational/size_ctx.rs` + `relational/size_effect/` | `ContainerSize` recognition (value-preserving cast peel) + per-call size-effects (`mod.rs` = the effect lattice and its `is_non_shrinking` gate, `derive.rs` = the per-callee derivation) |
| `relational/interproc_fault/` + `fault_lower/` | the interprocedural entry **facts** (one `Dbc` per function, the kernel `intersect` over its call sites) + the `recv.get(i) ?? d` retarget (`fault_lower/guard.rs` = the discharge proof, incl. the `discharged_faults` dataflow bridge) and the `recv.set(i, v)` write channel (`fault_lower/write.rs`) |
| `relational/units.rs` | which bodies are analysed and what each may assume at entry — the tier split and the invariant-seeding filters, both **cost** decisions |
| `relational/{class_invariant,invariant_solve}.rs` | publishing the verified invariants onto `HirProgram::class_invariants`, and the dataflow plumbing the invariant tiers share |
| `relational/accessor_stamp.rs` | recognises each container-accessor shape once and stamps it on `HirFunction::accessor` (`HirAccessor::{Length, BoundedRead, BoundedWrite}`), so the three consumers read a field instead of each walking every body |
| `relational/whole_program.rs` + `whole_program/{keys,propose,sites}.rs` | the greatest fixpoint over loop invariants and entry preconditions together — candidate proposal, per-round solve, summary derivation, verification |
| `relational/interface.rs` | **live**: the interface term set and the canonical key layout every stored summary is written in |
| `relational/cfg.rs` + `cfg/{shape,stmt,expr}.rs` | the constraint-CFG builder, split by responsibility (shape queries / statement lowering / expression spine) |
| `relational/grow{,_precondition}.rs` | grow-helper recognition, capacity-doubling transfer, `len <= newCap` discharge |

Tests: `axle_sema/src/tests/relational_{invariant,consume,interproc,whole_program,write_shape}.rs`
(sema e2e via the real front-end — `write_shape` pins the accessor recogniser
directly, because the proof half and the recognition half fail invisibly through
each other), `axle_cli/tests/integration/relational_bound_ir.rs` (IR guards,
covered < uncovered), and the sample pairs
`tests/samples/compile_pass/optimize/relational_{transitive,stencil,downneighbour,modulo,maskfield,writepath}_*.axle`.
Rung privacy: `compile_fail/classes/private_method_external_call.axle` +
`compile_pass/oop/private_method_internal_call.axle`.

---

## See also

### Foundational concepts

- **Three-term queries: a sum is asked, never stored** — the domain stores `x − y ≤ c` and nothing wider, so a constraint over a **sum** of two tracked terms is not representable. It is still answerable, because κ0 is the constant zero and a sum splits into two ordinary differences:
  ```text
  (a + b) − lo  =  (a − κ0) + (b − lo)  =  (b − κ0) + (a − lo)
  hi − (a + b)  =  (hi − a) + (κ0 − b)  =  (hi − b) + (κ0 − a)
  ```
  Either split bounds it, so the tightest is the min of the two — the kernel obligation module `axle_sema_kernel::bounds` answers that in `sum_ub` for the upper half and by the mirrored κ0 split inside `lower_holds` for the lower, both reached through the single `discharge` / `verdict` entry.

- **Two soundness gates worth naming** — (1) A field's address escaping the class: `&t.mask` is a legal same-module borrow, so `external_write::collect_stores` treats it as a write of that field — collected once for the whole program into `FieldWrites`, which each class then asks for its own fields. (2) `Param(0)`-as-`self` in a static method: `decompose::is_self` reads `Param(0)` as the receiver, which a *static* method does not have. A static method that breaks a candidate is caught by the verify pass itself; one that only *reads* an instance is sound because a verified class invariant holds for every instance.

- **Container internals — what the tier reaches, and its guards** — four defects had to close first: (1) an index may be a field, (2) a relation may be stated across a cast, (3) an array alias binds two names to one buffer (equality edge carries the length across), (4) a field rebind retires that field's length term (projected rather than forgotten).

### Related analyses

- [`value-range.md`](value-range.md) — the per-value `range` interpreter and `div_guard` this pass runs after, plus `loop_bounds_hoist`, the preheader-precheck tier that runs later in the same schedule.
- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — the lowering-time `bounds::infer` (constant AND-mask, static `T[N]`) and the `BoundsCheckPolicy` field codegen reads.
- [`lowering-stamps.md`](lowering-stamps.md) — where this pass sits in the schedule.
- [`conditional-fault-elision.md`](conditional-fault-elision.md) — the **general** mechanism: any function that faults (null / throw / trap) only under a relational guard `P`; prove `¬P` at a call and the box / poll / bounds branch all die together. Container accessors are one instance, not the scope.
