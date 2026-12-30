# Relational bounds-check elision — `hir_analyses/bounds/relational/`

**What.** The relational bounds pass: it elides an `arr[i]` guard by chaining
facts **between variables**, such as `i < n` and `n <= arr.length`.

**Why.** The other tiers reason against constants: the per-value interpreter
[`value-range`](value-range.md) and the lowering-time inference in
[`bounds`](../typing/bounds-analysis.md).

**How to read it.** The rule and example first, then what only this tier closes,
the sub-pages, the schedule and the files.

| Question | Where |
|---|---|
| Why is this access still guarded? | [limits](relational/limits.md), [dataflow](relational/dataflow.md) |
| Why is a container access guarded? | [invariants](relational/invariants.md), [positivity](relational/positivity.md), [size cap](relational/arraylist-size-cap.md) |
| Why does a fact not cross a call? | [interprocedural](relational/interprocedural.md) |
| Which file owns a mechanism? | [Files and tests](#files--tests) |

## The rule

- A proven index is stamped `BoundsCheckPolicy::Elided`; codegen reads the stamp
  and emits a bare GEP (CONV-001).
- The pass only upgrades a still-`Checked` access, so a pass that never runs
  leaves every guard in place.
- The pass is optional: a missing run costs performance, never correctness.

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

| Shape | Why the other tiers miss it | How this pass reaches it |
|---|---|---|
| **Transitive chains** — outer guard `if (n <= a.length)` plus loop guard `i < n` on a runtime-length `a` | [`range`](value-range/range.md) bounds against constants and cannot relate two variables | the two edges compose to `i < a.length` |
| **Merges** — a relation both arms of a branch establish | a per-edge join drops a relation held in two spellings | the forward must-dataflow meets predecessor states by intersection (`meet_states` in `relational/dataflow/flow.rs`); see *Merges* below |
| **Clamped indices** — `arr[(e).min(w - 1).max(0)]` under `w <= arr.length` | the clamped value is a call result, and the interval of `e` says nothing about `w` | the `min` / `max` call is stamped with its identity, each operand bounds the result, and `close_clamps` orders the two bounds against the state |
| **Variable AND-masks** — `arr[i & self.mask]` against a runtime buffer | `bounds::infer` handles only a *constant* `a & C` | `close_masks`, fed by the class invariants |
| **A literal index into a parameter's buffer** — `a[7]` in a callee whose every caller passes at least 8 cells | `range` reads no length for a parameter | the index is `κ0 + 7`, so its upper half is `κ0 − len ≤ −8`, an entry fact every site grants ([`interprocedural.md`](relational/interprocedural.md#what-a-call-site-binds)) |
| **A constant AND-mask against a prechecked length** — `table[x & 255]` after `if (table.length < 256) { return; }` | `range` reads a constant length only, and the table is a parameter | `x & c` with a non-negative literal `c` lies in `[0, c]` whatever `x` is, so the index is `κ0 + c` like a literal one; see *A constant AND-mask* below |
| **An unsigned value against a prechecked length** — `table[src[i] as i64]` over a `u8[]` after `if (table.length < 256) { return; }` | `range` reads a constant length only, and the table is a parameter | an unsigned expression of at most 32 bits lies in `[0, max]` by its type, so the index is `κ0 + max` like a masked one; see *An unsigned value* below |
| **Container class invariants** — the SwissTable `self.keys[h & self.mask]` | needs the non-local `mask == cap - 1 ∧ keys.length == cap ∧ cap >= 1`, spanning the constructor, the grow method and the accessor | the invariant tier infers, verifies and spends it |

Details of three rows:

- **Merges.** The `ArrayList` `size <= cap` tier is a class invariant, not a
  merge: see [`relational/invariants.md`](relational/invariants.md).
- **A constant AND-mask.** The index is `κ0 + c` like a literal one, and its
  upper half is the entry fact `κ0 − len ≤ −(c + 1)` the guard seeds. The
  operand may be any scalar, a lane
  read of a vector included. The ceiling is `mask_ceiling` in `bounds/affine.rs`
  (bound: `Interval::and_mask`), read by `graph/extract.rs`.
- **An unsigned value.** The index is `κ0 + max` unless it has an offset form of
  its own:
  - `i + 1` over an unsigned `i` stays `i + 1`, the relation to the loop bound
    being the stronger fact;
  - while an unsigned `i - 1` wraps above the buffer and keeps the ceiling.

  A widening cast is looked through, a narrowing cast is the expression's own
  type, and a signed type is refused because it sign-extends to a negative index
  (`unsigned_ceiling` in `bounds/affine.rs`).

---

## Pages

| Page | Covers |
|---|---|
| [domain.md](relational/domain.md) | The sparse difference-bound kernel, the Axle→kernel vocabulary mapping (`Term`, `KeyMap`, `decompose`), and the kernel's primitive transfers |
| [dataflow.md](relational/dataflow.md) | The CFG, forward must-dataflow transfer, the field closure (`KeyClosure`) / `close_masks` / `close_selections` / `close_clamps` / `close_products`, the fault-elision bridge, and width stamping |
| [invariants.md](relational/invariants.md) | Class-invariant inference and verification, field privacy as the enabling contract, and soundness discipline |
| [positivity.md](relational/positivity.md) | The `cap >= 1` floor of a container, assumed at entry and discharged at every call that rebinds the field |
| [arraylist-size-cap.md](relational/arraylist-size-cap.md) | `len <= cap` of a growing `ArrayList`: the grow transfer, its precondition, and where the tier stops |
| [interprocedural.md](relational/interprocedural.md) | Entry facts, the dijkstra wall that motivated the whole-program fixpoint, and what the co-inductive engine proves |
| [limits.md](relational/limits.md) | Where composition succeeds but the local engine cannot, what requires data invariants, and why an alias oracle does not pay here |

---

## Schedule

The three relational rows sit in the `fault_rows` of the analyses table, which
opens with `callee_writes`, the write summary the `relational` row requires
(`crates/2-sema/axle_sema_passes/src/hir_analyses/schedule_bounds.rs`). They come after
the bounds rows (`range`, `bounds_dom`, `bounds_redundancy`) and after
`template_body` and `realloc_idiom`:

| Row | Function | Requires (must run first) |
|---|---|---|
| `relational` | `relational::run` | `range`, `callee_writes`, `index_signedness` |
| `accessor_shape` | `relational::stamp_accessor_shapes` | `relational` |
| `fault_lower` | `relational::elide_conditional_faults` | `relational`, `accessor_shape`, `index_signedness` |

All three rows are `optional`. The rows that follow (`accessor_coalesce`,
`narrowing_roundtrip`, the `*_post_fault` recomputations) are described in
[`conditional-fault-elision.md`](conditional-fault-elision.md); the full order is
in [`lowering-stamps.md`](lowering-stamps.md).

---

## Files & tests

Seven folders, one per mechanism the pass is made of:

| Folder | Mechanism |
|---|---|
| `domain` | the vocabulary and the constraint policy |
| `graph` | the CFG build |
| `dataflow` | the solve and the read-back |
| `invariant` | the class invariants |
| `container` | the capacity tiers the invariants rest on |
| `interproc` | what crosses a call |
| `fault` | the conditional-fault elision |

`mod.rs` declares them and re-exports every member, so
`crate::hir_analyses::relational::<module>` names a module wherever it sits; that
re-export list is the one place the layout meets the paths. Every path below is
under `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/` unless it starts with
`crates/`.

### Entry and support

| File | Role |
|---|---|
| `crates/2-sema/axle_sema_kernel/src/relational/` | the difference-bound domain (L0), files listed below the table |
| `affine.rs` | the affine-index shape shared with `bounds_redundancy`, and the constant ceilings of a masked or unsigned index |
| `relational/run.rs` | the pass entry `run`: the phase sequence from program-wide inputs to the stamped elisions |
| `relational/mod.rs` | the folder's wiring and re-export surface, plus the test probes |
| `relational/methods.rs` | the program-wide `(class, method-slot) → FunctionId` table every phase resolves a `Method` call through |
| `relational/trace.rs` | the env-gated trace (`AXLE_REL_TRACE`), zero cost when off |

The kernel domain `crates/2-sema/axle_sema_kernel/src/relational/` holds:

- `mod.rs` (store, `query_diff`, `relax_from`);
- `graph.rs` and `graph/` (layout, walk, row);
- `rows.rs`;
- `zone.rs` (transfers);
- `summary.rs`, `step.rs`, `guarantee.rs`, `access_fact.rs`, `feasibility.rs`,
  `keys.rs`;
- `coincident.rs` (the refusal when a result overwrites its own operand);
- `windows.rs` (the per-type integer windows, `TypeWindows`);
- `gated.rs` (premise-gated transfers: masks, quotients, extrema, clamps; see
  [`../../overview/kernels/domains.md`](../../overview/kernels/domains.md));
- plus `tests.rs`.

### `domain/` and `graph/`

| File | Role |
|---|---|
| `relational/domain/terms.rs` | `Term` (incl. `PlaceField` / `ContainerSize`), `Place`, `Rel`, `KeyMap` — the vocabulary |
| `relational/domain/field_classes.rs` | which class each name holds, so a field store kills only the relations over objects it can reach |
| `relational/domain/decompose.rs` + `decompose/{conditions,operands,extremum}.rs` | HIR condition → difference constraints, split as listed below the table |
| `relational/graph/cfg.rs` + `graph/cfg/{shape,stmt,expr,queries,wire,access_fact,assign_facts,window_scan,extremum,tests}.rs` | the constraint-CFG builder, split by responsibility, as listed below the table |
| `relational/graph/cfg_types.rs` | the per-node `Payload` the builder produces and the solver reads — data only |
| `relational/graph/{extract,record,seed,field_barrier}.rs` | shape extraction, access records, assign seeds, the constructs that could rebind a `self` field unseen |
| `relational/graph/parking_callees.rs` | the functions a call to which may park the task, lifted from the suspension fixpoint for the field-barrier scan |

The `decompose/` files:

- `conditions.rs` is the condition split;
- `operands.rs` holds `operand_affine` and `is_self`;
- `extremum.rs` recognises a stamped signed `min` / `max` call.

The `graph/cfg/` files are split by responsibility:

- loop lowering (`loops.rs`: `while`, `for`, `for-of`, `do-while`);
- shape queries;
- statement lowering;
- expression spine;
- the relation a checked access leaves behind;
- what an assigned minimum or maximum proves.

### `dataflow/`

| File | Role |
|---|---|
| `relational/dataflow/flow.rs` | the forward-dataflow engine — `run_dataflow`, transfer, meet and widen, `node_kills`, `solve_unit`, the `cs >= 0` floor |
| `relational/dataflow/merge.rs` | the pinned merge and `in_state`, the in-state read the solve and `read_solved` share |
| `relational/dataflow/units.rs` | which bodies are analysed and what each may assume at entry — the tier split and the invariant-seeding filters, both **cost** decisions |
| `relational/dataflow/harvest.rs` | what is read off a solve, hence which bodies are worth one |
| `relational/dataflow/read_solved.rs` | the single reader of a converged unit state (`solve` = access elision) |
| `relational/dataflow/bridged_access.rs` | the slot access a `recv.get(i)` shaped call stands for, and where its index sits |
| `relational/dataflow/interface_facts.rs` | what a call proves about its actuals, restated over the callee's canonical keys |
| `relational/dataflow/nonneg.rs` (and `nonneg/def_scan.rs`) | the nonneg fixpoint, the lower-bound witness the upper bound needs, over a scan of every local's definitions |
| `relational/dataflow/{call_site_verdicts,guarded_steps}.rs` | described in [`relational/dataflow.md`](relational/dataflow.md) |
| `relational/dataflow/width_stamp.rs` | the width witness projected onto the narrowing casts it justifies |

### `invariant/` and `container/`

| File | Role |
|---|---|
| `relational/invariant/invariant.rs` | the edge vocabulary, and the walk over the program's classes |
| `relational/invariant/class_derivation.rs` | one class, from its constructor's candidates to the published edges |
| `relational/invariant/verify.rs` | one round of the assume-guarantee descent: which methods are asked, what each assumes, what a refusal withdraws |
| `relational/invariant/template_instances.rs` | which instance of a generic class derives the invariant its siblings share, on the kernel's `ClaimTable` |
| `relational/invariant/edge_fields.rs` | which fields an invariant edge names |
| `relational/invariant/invariant_solve.rs` | solving one body and reading its exits; a constructor solved once per class |
| `relational/invariant/class_invariant.rs` | publishing the verified invariants onto `HirProgram::class_invariants` |
| `relational/invariant/consume.rs` | seeding a consumer with the invariants + the state-gated closures (`close_masks`, `close_quotients`, `close_products`, `close_selections`, `close_clamps`) |
| `relational/invariant/{external_write,field_mutation,place_inv}.rs` | the soundness gates on which writers the fixpoint may trust, and the `self`-rooted → place-rooted instantiation |
| `relational/invariant/{literal_writes,static_lengths}.rs` | edges kept without modelling the writer (a field only ever given an admitted literal) and the length a static-array field has by its type |
| `relational/container/positivity.rs` + `{positivity_discharge,positivity_local}.rs` | interprocedural `cap >= 1` (write path), gated on `is_private`; the caller-side and the local-definition halves of its discharge |
| `relational/container/grow.rs` | grow-helper recognition + the capacity-doubling transfer |
| `relational/container/grow_precondition.rs` | the `len <= newCap` discharge that transfer leaves behind |
| `relational/container/field_guard.rs` | the dominating `q > self.field`, read once for the two discharges that carry it to a call |
| `relational/container/field_write.rs` | the one "which fields does this body rewrite?" walk, shared by the tiers above; a bare read becomes a term through `Term::named_by` / `Place::named_by` (`domain/terms.rs`) |

### `interproc/` and `fault/`

| File | Role |
|---|---|
| `relational/interproc/interface.rs` | the interface term set and the canonical key layout every stored summary is written in |
| `relational/interproc/call_world.rs` | whether the direct calls are all the calls (`CallWorld`) |
| `relational/interproc/sealed_callees.rs` | the gate for which functions' entry facts may be concluded from the recorded call sites |
| `relational/interproc/size_ctx.rs` + `interproc/size_effect/` | `ContainerSize` recognition (value-preserving cast peel) + per-call size effects |
| `relational/interproc/whole_program.rs` + `whole_program/{unit,assumed,candidate,fixpoint,keys,propose,sites}.rs` | the greatest fixpoint over loop invariants and entry preconditions together, one file per step listed below the table |
| `relational/interproc/accessor_stamp.rs` | recognises each container-accessor shape once and stamps it on `HirFunction::accessor` (`HirAccessor::{Length, BoundedRead, BoundedWrite}`) |
| `relational/fault/fault_summary.rs` | the general leading-fault-guard extraction |
| `relational/fault/interproc_fault/{entry,call_site,receiver}.rs` | the interprocedural entry **facts** (one `Dbc` per function, the kernel `intersect` over its call sites), what one call site proves, and the length-read metadata |
| `relational/fault/fault_lower/` | the `recv.get(i) ?? d` retarget and the `recv.set(i, v)` write channel, one file per step listed below the table |

`interproc/size_effect/`:

- `mod.rs` is the effect lattice and its `is_non_shrinking` gate;
- `derive.rs` is the per-callee derivation;
- `tracked.rs` is the binding an effect is tracked on, and what one expression
  does to its size.

`interproc/whole_program/{unit,assumed,candidate,fixpoint,keys,propose,sites}.rs`
cover, in order: one unit's solve, what a round assumes, the candidate, the
driver, the key layout, candidate proposal, call-site reading.

`accessor_stamp.rs` stamps the shape once, so the three consumers read a field
instead of each walking every body.

`fault/fault_lower/`:

- `run.rs` the pass entry and its whole-program indexes;
- `guard.rs` is the discharge proof (incl. the `discharged_faults` dataflow
  bridge);
- `lower.rs` + `route.rs` the retargeting walk;
- `kill.rs` the guard invalidation;
- `recognise.rs` the shape predicates;
- `splice.rs` the graft helpers;
- `write.rs` the write channel.

### Tests

| Where | What it pins |
|---|---|
| `crates/2-sema/axle_sema/tests/pipeline/relational_{consume,class_invariant_stamp,unsat_state}.rs`, `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/{invariant,interproc,whole_program,write_shape}_tests.rs` | sema end to end through the real front end (see the `write_shape` note below the table) |
| `crates/6-tools/axle_cli/tests/integration/relational_*_ir.rs`, `relational_bound_ir.rs` | IR guards: the covered sample carries fewer traps than its uncovered twin |
| `tests/samples/compile_pass/optimize/relational_*.axle` | the `_covered` / `_uncovered` sample pairs, listed below the table |
| `tests/samples/compile_fail/classes/private_method_external_call.axle`, `tests/samples/compile_pass/oop/private_method_internal_call.axle` | the privacy rung the positivity tier rests on |

`write_shape` pins the accessor recogniser directly, because the proof half and
the recognition half fail invisibly through each other.

The sample pairs include, for example:

- `relational_transitive_*`, `relational_stencil*`, `relational_downneighbour_*`;
- `relational_modulo_*`, `relational_maskfield_*`, `relational_writepath_*`;
- `relational_forof_*`, `relational_forloop_*`, `relational_dowhile_*`.

---

## Foundational concepts

- **Three-term queries: a sum is asked, never stored.** The domain stores
  `x − y ≤ c` and nothing wider, so a constraint over a **sum** of two tracked
  terms is not representable. It is still answerable, because κ0 is the constant
  zero and a sum splits into two ordinary differences:
  ```text
  (a + b) − lo  =  (a − κ0) + (b − lo)  =  (b − κ0) + (a − lo)
  hi − (a + b)  =  (hi − a) + (κ0 − b)  =  (hi − b) + (κ0 − a)
  ```
  Either split bounds it, so the tightest is the min of the two. The kernel
  obligation module `axle_sema_kernel::bounds` answers the upper half in `sum_ub`
  and the lower half through the mirrored κ0 split inside `lower_holds`. Both are
  reached through the single `discharge` / `verdict` entry.

- **Two soundness gates worth naming.**
  1. A field's address escaping the class: `&t.mask` is a legal same-module
     borrow, so `external_write::collect_stores` treats it as a write of that
     field. It is collected once for the whole program into `FieldWrites`, which
     each class then asks for its own fields.
  2. The receiver of a static method: `decompose::is_self` reads the receiver
     from the function's `receiver_param`, never from position, because a static
     method's `Param(0)` is an ordinary argument. A static method that breaks a
     candidate is caught by the verify pass itself. One that only *reads* an
     instance is sound, because a verified class invariant holds for every
     instance.

- **Container internals — what the tier needs from the domain.** Four things the
  domain must handle before the container tier is sound:
  1. an index may be a field;
  2. a relation may be stated across a cast;
  3. an array alias binds two names to one buffer, so the equality edge carries
     the length across;
  4. a field rebind retires that field's length term, which is projected rather
     than forgotten.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Facts about array contents (data invariants) | not built: the domain relates lengths and indices, never the values an array holds | a whole-program data-invariant analysis feeding the `relational` domain ([`limits.md`](relational/limits.md)) |
| Call gate on loop hoisting (`loop_bounds_hoist`) | not an alias oracle: a call to user code vetoes the hoist unless the callee is stable (re-points no array, frees nothing, stores only scalars, returns) | behind `loops/loop_bounds_hoist/scan.rs` (`runs_user_code`) and the LICM veto |
| Relations across a cast or a sum of two tracked terms | sums are answered by splitting into two differences (`sum_ub`), not stored; casts are peeled at the comparison that reads them | `axle_sema_kernel::bounds::sum_ub` |

## See also

- [`value-range.md`](value-range.md) — the per-value `range` interpreter and
  `div_guard` this pass runs after, plus `loop_bounds_hoist`, the
  preheader-precheck tier that runs later in the same schedule.
- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — the
  lowering-time `bounds::infer` (constant AND-mask, static `T[N]`) and the
  `BoundsCheckPolicy` field codegen reads.
- [`lowering-stamps.md`](lowering-stamps.md) — where this pass sits in the
  schedule.
- [`conditional-fault-elision.md`](conditional-fault-elision.md) — the **general**
  mechanism: any function that faults (null / throw / trap) only under a
  relational guard `P`; prove `¬P` at a call and the box / poll / bounds branch
  all die together. Container accessors are one instance, not the scope.
