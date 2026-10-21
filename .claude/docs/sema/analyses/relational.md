# Relational bounds-check elision — `hir_analyses/bounds/relational/`

## What, why, how

An array access `arr[i]` is guarded by a runtime check `0 ≤ i < arr.length`
unless sema can prove it. The **relational** pass proves it by reasoning
**between variables**: it records facts such as `i < n` and `n <= arr.length`,
then chains them. Its neighbours reason against constants: the per-value
interpreter [`value-range`](value-range.md) and the lowering-time inference in
[`bounds`](../typing/bounds-analysis.md).

When the chain proves the index in range, the pass stamps
`BoundsCheckPolicy::Elided` on that access. Codegen reads the stamp and emits
a bare GEP, following *sema decides, codegen transcribes* (CONV-001). The pass
only ever upgrades a still-`Checked` access, so a pass that never runs leaves
every guard in place.

The pass is optional: a missing run costs performance, never correctness.

## Worked example

Illustrative: the declaration of `total` is left out.

```axle
fn sum(a: i32[], n: i64) -> i64 {
    if (n <= a.length) {          // fact 1: n <= len(a)
        for (i of 0..n) {         // fact 2: 0 <= i < n
            total += a[i];        // needs 0 <= i < len(a)
        }
    }
    return total;
}
```

The domain stores each fact as a difference bound `x − y ≤ c`, drawn as an
edge `y → x` of weight `c`. The check composes the edges:

```text
   len ──(0)──▶ n ──(−1)──▶ i
        n − len ≤ 0     i − n ≤ −1
                │
                ▼  composed along len → n → i
        i − len ≤ −1   i.e.  i < len   ⇒  the access elides
```

A path from `len` to `i` of total weight `−1` or less proves `i < len`. The
strict loop bound `i < n` contributes the `−1`; the outer guard
`n <= a.length` contributes `0`.

## What it closes that the others cannot

- **Transitive chains** — an outer guard `if (n <= a.length)` and a loop guard
  `i < n` compose to `i < a.length` on a *runtime-length* `a`. The constant
  reasoning of [`range`](value-range/range.md) cannot relate two variables.
- **Merges** — a relation that *both* arms of a branch establish survives the
  merge: the forward must-dataflow meets predecessor states by intersection
  (`meet_states` in `bounds/relational/dataflow/flow.rs`). The `ArrayList`
  `size <= cap` tier is not closed this way; it is a class invariant, see
  [`relational/invariants.md`](relational/invariants.md).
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
| [limits.md](relational/limits.md) | Where composition succeeds but the local engine cannot, what requires data invariants, and why an alias oracle does not pay here |

---

## Schedule

The relational row sits in the fault rows of the analyses table, after the
bounds rows (`range`, `bounds_dom`, `bounds_redundancy`):

| Row | Requires (must run first) |
|---|---|
| `relational` (`relational::run`) | `range`, `purity`, `index_signedness` |
| `accessor_shape` (`relational::stamp_accessor_shapes`) | `relational` |
| `fault_lower` (`relational::elide_conditional_faults`) | `relational`, `accessor_shape`, `index_signedness` |

All three rows are `optional`. See [`lowering-stamps.md`](lowering-stamps.md)
for the full order.

---

## Files & tests

Seven folders, one per mechanism the pass is made of: `domain` the vocabulary,
`graph` the CFG build, `dataflow` the solve, `invariant` the class invariants,
`container` the capacity tiers, `interproc` what crosses a call, `fault` the
conditional-fault elision. `mod.rs` declares them and re-exports every member,
so `crate::hir_analyses::relational::<module>` still names a module wherever it
sat before; that re-export list is the one place the layout meets the paths.

| File | Role |
|---|---|
| `axle_sema_kernel/src/relational/{mod,tests}.rs` | the difference-bound domain (L0) + its unit/property tests |
| `relational/run.rs` | the pass entry `run`, the phase sequence from program-wide inputs to the stamped elisions |
| `relational/mod.rs` | the folder's wiring and re-export surface, plus the test probes |
| `relational/domain/terms.rs` | `Term` (incl. `PlaceField`/`ContainerSize`) / `Rel` / `KeyMap` (the vocabulary) |
| `relational/domain/decompose/` | HIR condition → difference constraints: `conditions.rs` (the condition split), `operands.rs` (`operand_affine`, `is_self`) — the policy split out of `terms.rs` |
| `relational/domain/ty_facts.rs` | the two type questions the rest of the pass asks (element width, cast peel) |
| `relational/graph/cfg.rs` + `graph/cfg/{shape,stmt,expr,queries,wire,tests}.rs` | the constraint-CFG builder, split by responsibility (shape queries / statement lowering / expression spine) |
| `relational/graph/cfg_types.rs` | the per-node [`Payload`] the builder produces and the solver reads — data only |
| `relational/graph/{extract,record,seed}.rs` | shape extraction, access records, assign seeds |
| `relational/dataflow/flow.rs` | the forward-dataflow engine — `run_dataflow` + transfer, meet/widen, `node_kills`, `converged_out`, the `cs >= 0` floor |
| `relational/dataflow/merge.rs` | the pinned merge and `in_state`, the in-state read the solve and `read_solved` share |
| `relational/dataflow/units.rs` | which bodies are analysed and what each may assume at entry — the tier split and the invariant-seeding filters, both **cost** decisions |
| `relational/dataflow/read_solved.rs` | the single reader of a converged unit state (`solve` = access elision) |
| `relational/dataflow/nonneg.rs` | the nonneg fixpoint — the lower-bound witness the upper bound needs |
| `relational/dataflow/width_stamp.rs` | the width witness projected onto the narrowing casts it justifies |
| `relational/invariant/invariant.rs` | class-invariant inference + assume-guarantee verify |
| `relational/invariant/invariant_solve.rs` | the dataflow plumbing the invariant tiers share |
| `relational/invariant/class_invariant.rs` | publishing the verified invariants onto `HirProgram::class_invariants` |
| `relational/invariant/consume.rs` | Stage 2 seeding + `close_masks` |
| `relational/invariant/{external_write,field_mutation,place_inv}.rs` | the soundness gates on which writers the fixpoint may trust, and the `self`-rooted → place-rooted instantiation |
| `relational/container/positivity.rs` + `{positivity_discharge,positivity_local}.rs` | interprocedural `cap >= 1` (write path), gated on `is_private`; the caller-side and the local-definition halves of its discharge |
| `relational/container/grow.rs` | grow-helper recognition + the capacity-doubling transfer |
| `relational/container/grow_precondition.rs` | the `len <= newCap` discharge that transfer leaves behind |
| `relational/interproc/interface.rs` | the interface term set and the canonical key layout every stored summary is written in |
| `relational/interproc/size_ctx.rs` + `interproc/size_effect/` | `ContainerSize` recognition (value-preserving cast peel) + per-call size-effects (`mod.rs` = the effect lattice and its `is_non_shrinking` gate, `derive.rs` = the per-callee derivation) |
| `relational/interproc/whole_program.rs` + `interproc/whole_program/{keys,propose,sites}.rs` | the greatest fixpoint over loop invariants and entry preconditions together — candidate proposal, per-round solve, summary derivation, verification |
| `relational/interproc/accessor_stamp.rs` | recognises each container-accessor shape once and stamps it on `HirFunction::accessor` (`HirAccessor::{Length, BoundedRead, BoundedWrite}`), so the three consumers read a field instead of each walking every body |
| `relational/fault/fault_summary.rs` | the general leading-fault-guard extraction |
| `relational/fault/interproc_fault/` + `fault/fault_lower/` | the interprocedural entry **facts** (one `Dbc` per function, the kernel `intersect` over its call sites) + the `recv.get(i) ?? d` retarget (`fault_lower/guard.rs` = the discharge proof, incl. the `discharged_faults` dataflow bridge) and the `recv.set(i, v)` write channel (`fault_lower/write.rs`) |
| `relational/methods.rs` | the program-wide `(class, method-slot) → FunctionId` table every phase resolves a `Method` call through |
| `relational/trace.rs` | the env-gated trace (`AXLE_REL_TRACE`), zero cost when off |

Tests: `axle_sema/src/tests/relational_{invariant,consume,interproc,whole_program,write_shape}.rs`
(sema e2e via the real front-end — `write_shape` pins the accessor recogniser
directly, because the proof half and the recognition half fail invisibly through
each other), `axle_cli/tests/integration/relational_bound_ir.rs` (IR guards,
covered < uncovered), and the sample pairs
`tests/samples/compile_pass/optimize/relational_{transitive,stencil,downneighbour,modulo,maskfield,writepath,forof,forloop,dowhile}_*.axle`.
Privacy rung: `tests/samples/compile_fail/classes/private_method_external_call.axle`
and `tests/samples/compile_pass/oop/private_method_internal_call.axle`.

---

## See also

### Foundational concepts

- **Three-term queries: a sum is asked, never stored** — the domain stores `x − y ≤ c` and nothing wider, so a constraint over a **sum** of two tracked terms is not representable. It is still answerable, because κ0 is the constant zero and a sum splits into two ordinary differences:
  ```text
  (a + b) − lo  =  (a − κ0) + (b − lo)  =  (b − κ0) + (a − lo)
  hi − (a + b)  =  (hi − a) + (κ0 − b)  =  (hi − b) + (κ0 − a)
  ```
  Either split bounds it, so the tightest is the min of the two. The kernel obligation module `axle_sema_kernel::bounds` answers the upper half in `sum_ub`, and the lower half through the mirrored κ0 split inside `lower_holds`. Both are reached through the single `discharge` / `verdict` entry.

- **Two soundness gates worth naming** — (1) A field's address escaping the class: `&t.mask` is a legal same-module borrow, so `external_write::collect_stores` treats it as a write of that field. It is collected once for the whole program into `FieldWrites`, which each class then asks for its own fields. (2) The receiver of a static method: `decompose::is_self` reads the receiver from the function's `receiver_param`, never from position, because a static method's `Param(0)` is an ordinary argument. A static method that breaks a candidate is caught by the verify pass itself. One that only *reads* an instance is sound, because a verified class invariant holds for every instance.

- **Container internals — what the tier needs from the domain** — four things the domain must handle before the container tier is sound: (1) an index may be a field, (2) a relation may be stated across a cast, (3) an array alias binds two names to one buffer, so the equality edge carries the length across, and (4) a field rebind retires that field's length term, which is projected rather than forgotten.

### Related analyses

- [`value-range.md`](value-range.md) — the per-value `range` interpreter and `div_guard` this pass runs after, plus `loop_bounds_hoist`, the preheader-precheck tier that runs later in the same schedule.
- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — the lowering-time `bounds::infer` (constant AND-mask, static `T[N]`) and the `BoundsCheckPolicy` field codegen reads.
- [`lowering-stamps.md`](lowering-stamps.md) — where this pass sits in the schedule.
- [`conditional-fault-elision.md`](conditional-fault-elision.md) — the **general** mechanism: any function that faults (null / throw / trap) only under a relational guard `P`; prove `¬P` at a call and the box / poll / bounds branch all die together. Container accessors are one instance, not the scope.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Facts about array contents (data invariants) | Not built: the domain relates lengths and indices, never the values an array holds | A whole-program data-invariant analysis feeding the `relational` domain; see [`relational/limits.md`](relational/limits.md) |
| Call gate on loop hoisting (`loop_bounds_hoist`, the alias oracle) | Not an alias oracle: a call to user code vetoes the hoist unless the callee is stable (re-points no array, frees nothing, stores only scalars, returns) | Behind `loops/loop_bounds_hoist/scan.rs` (`runs_user_code`) and the LICM veto |
| Relations across a cast or a sum of two tracked terms | Sums are answered by splitting into two differences (`sum_ub`), not stored; casts are peeled where `ty_facts` allows | `axle_sema_kernel::bounds::sum_ub` and `relational/domain/ty_facts.rs` |
