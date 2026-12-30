# Sema pipeline — staged orchestration

**What.** The order in which sema runs its phases, from the AST to the stamped
HIR codegen reads: stdlib synthesis, pre-passes, lowering, blocking checks,
transforms, analyses.

**Why.** Each phase relies on an invariant the phase before it established: a
check must see the natural body, a transform must not run on a HIR a check
rejected, an optional rewrite must not change a verdict. The order is part of
the contract, not a tuning choice.

**How to read.** [The gates](#the-gates) draws the stages and the refusals
between them. [The sequence in full](sequence.md) names every step, and
[the blocking-check schedule](blocking-checks.md) is the stage with the most
rows. The sections here explain the driver, the pass tables and the rows placed
early.

## Where the driver lives

`SemaPipeline` (`crates/2-sema/axle_sema/src/driver/orchestrate.rs`) is the
driver. It owns one ordering and one rule: lower, then run the passes on a
program no earlier step has refused. Each half is a crate with one door.

```
api.rs  AnalyzeOptions ─┬─► LoweringOptions ──► Lowering ──► Lowered { program, errors }
                        │                                            │
                        │                              errors empty? │
                        │                                            ▼
                        └─► RunRequest ───────────────────────► ProgramRun.run()
```

| Where | Holds |
|---|---|
| `axle_sema/src/api.rs` | the three entry points and the split of `AnalyzeOptions` into the two requests |
| `axle_sema/src/driver/orchestrate.rs` | the driver: lower, gate, run the passes, sort the diagnostics |
| `axle_sema_lowering/src/lowering/mod.rs` | `Lowering`: lower every crate, freeze the name tables |
| `axle_sema_lowering/src/lowering/per_crate.rs` | the per-crate loop: stdlib synthesis, name registration, body lowering |
| `axle_sema_lowering/src/lowering/exports.rs` | export recording for a workspace |
| `axle_sema_lowering/src/lowering/crate_front.rs` | the per-crate input, the exported-type name extractor |
| `axle_sema_passes/src/pipeline/program_run.rs` | the late phases: the tables, machine lowering, invariants |
| `axle_sema_passes/src/pipeline/checks_schedule.rs` | the blocking-check table |
| `axle_sema_passes/src/pipeline/whole_order.rs` | the four tables' orders checked as one sequence |

A single-crate build wraps its one `Program` as a `CrateFront` with
`CrateId::ROOT` (`Lowering::of_program`). The workspace entry point
(`build_workspace_with_opts` → `Lowering::of_workspace`) runs the same loop body
over N dependency-ordered crates sharing one id-space.

## Before lowering

`LoweringOptions::vet_and_select` (in
`crates/2-sema/axle_sema_lowering/src/lowering/select.rs`) runs over the unfiltered AST, in two
steps:

1. `pre_passes::annotation_check::check` holds every `@<name>` to its spec through
   the kernel's annotation engine.
2. `pre_passes::target_filter::apply` drops what `@target` excludes.

The check runs first because a misspelled annotation is wrong on every target.

| Fault | Code |
|---|---|
| an unknown annotation name | E0011 |
| a known annotation off its sites | E0012 |
| a missing or unknown value | E0011 |
| a malformed or contradictory value, a second `@target` or `@upsert` among them | E0001 |

See [`../../errors/codes/types-and-members.md`](../../errors/codes/types-and-members.md)
and [`../../overview/ports.md`](../../overview/ports.md).

## The gates

`run()` is a thin wrapper over `run_recovering()`, the driver. The driver always
returns the lowered HIR together with its diagnostics, because the LSP needs the
HIR even when a file does not compile; `run()` turns a non-empty diagnostic list
into `Err`.

Name registration always runs. An empty error list gates everything after it:

- once before the passes;
- once after the blocking checks;
- again after each later step that can refuse (machine lowering, the second reach verdict, the post-check transforms).

Refusals found before the lowering (the AST vetting) enter the same list on both
doors. The LSP door and the strict door therefore agree on what stops the passes.
The strict door simply returns before lowering.

```text
run_recovering()
 ├─ whole_order::report_if_invalid        (the table order, checked once per process)
 ├─ lower_all_crates → freeze             (stdlib synthesis, names, bodies, id freeze)
 └─ gate 1: no errors so far?
     ├─ pre-check transforms  ([owning_tuples → native_launch → machine_clone, when code is emitted] → lent_arguments,
     │                         site_constructor → synth_destructors → bound_dispatch → param_keeps
     │                         → object_sharing → [crate_symbols, workspace only],
     │                         param_passing, for_of_range_end, const_fold … ctor_inline,
     │                         returns_owned_string → escape_analyse → escape_promote,
     │                         upsert_idiom → string_acquire
     │                         → returns_owned_string_after_acquire → param_keeps_after_acquire
     │                         → materialize_temps)
     ├─ reach, first verdict  (before the checks: drops the bodies they are not asked to judge)
     ├─ blocking checks       (⟂ rows are mutating transforms; the last row stamps ffi_string_ownership)
     └─ gate 2: no errors after the blocking checks?
         ├─ string_array_release::run
         ├─ reach::drop_unemittable (carried library bodies codegen cannot lower)
         ├─ machine lowering    (skipped when no code is emitted, e.g. LSP)
         ├─ gate 3: no errors after machine lowering?
         ├─ reach, second verdict (a binary only: drops the bodies `main` cannot reach)
         ├─ gate 4: no errors after reach?
         ├─ post-check transforms
         ├─ gate 5: no errors after the post-check transforms?
         ├─ final releases      (only when code is emitted: reads back what each body releases)
         ├─ analyses          (hir_analyses::run_all)
         ├─ debug invariants  (debug builds only)
         └─ late trait checks (E0605/E0709 gated, E0610 always)
 └─ sort diagnostics on every exit path
```

No phase runs on a HIR a preceding step has rejected: gate 2 holds that for the
late phases, and gates 3 to 5 hold it between them.

The order is non-negotiable. Each step's position is justified by an invariant a
later step depends on, and each phase method states its reason in a doc comment.

The first reach verdict follows `UnreachedBodies`:

| Value | What is dropped before the checks |
|---|---|
| `Kept` | nothing |
| `Dropped`, one crate | nothing: the built crate is judged whole |
| `Dropped`, a workspace | dependency bodies that neither the entry nor the built crate reaches |
| `DroppedBeforeChecks` | every body the entry does not reach |

## The pass tables

The ordered sequences (blocking checks, transforms, analyses) are authored as
**pass tables** run by the kernel driver `axle_sema_kernel::pass::Pipeline`.

### A row

Each row is a
`PipelineEntry { label, tier, requires, provides, forbids, gate, pass, on_ran }`.

- `Pipeline::try_new` rejects a table whose edges are unmet or duplicated, in
  every build profile.
- A malformed table surfaces as the internal diagnostic
  `SemanticError::pass_schedule_invalid` (via `axle_sema_passes::pass::report`), not as
  a run out of order.
- Execution follows the declared order and never re-sorts.

### The tier

Each row declares a **`PassTier`**: what it is permitted to do. `check_order`
enforces two rules over that axis:

1. no `Optimise` row precedes a `Verify` row;
2. no `Verify` / `Lower` row `requires` an `Optimise` row.

The second rule is what makes an optional pass removable: if mandatory work read
what an optional pass produced, disabling it would remove a fact, not a
refinement.

The tier is structural, not a label. A row's `pass` is built by an adapter that
matches it:

| Tier | Adapter | What the adapter enforces |
|---|---|---|
| `Verify` | `VerifyPass` | the body takes `&HirProgram`, so a check that tried to rewrite would not compile |
| `Lower` / `Optimise` | `RewritePass` or `FnPass` | a `RewritePass` row declares what its rewrite destroys |
| a stamp | `StampPass` | it only adds an answer, so it has nothing to destroy |

### What a rewrite destroys

A row that rewrites the HIR declares which derived facts it spoils
(`axle_sema_passes::pass::facts::FactSet`). The driver applies the declaration: the
pass never holds it, so there is no call to omit.

One fact so far, `SemaFact::DropPlan`: the scope-exit cleanups match the
allocations they were chosen for.

| Role | Rows |
|---|---|
| publishes it (through `on_ran`) | `drop_insertion` |
| declare it destroyed | `escape_analyse`, `escape_promote`, `factory_inline`, `ctor_inline`, `array_idioms`, and `const_fold` when a fold freezes an allocation's count |

Applying an invalidation **clears**; it does not recompute. Clearing before the
producer costs nothing. Clearing after it leaves the bit false to the end of
sema, where `HirProgram::assert_analyses_ran` names it, instead of the program
freeing a frame address.

### The `-O0` floor

`AnalyzeOptions::optional_passes` (threaded from the CLI's
`OptLevel::enables_hir_transforms`) decides whether the `Optimise` transforms
run at all. `-O0` keeps only what `Transform::tier` classifies `Lower`; `-O1`
and above run the full set.

The `Lower` transforms, each with its reason at the verdict:

- `param_passing`;
- `escape_analyse`, which stamps the escape verdict `drop_insertion` reads: a
  fact, not a rewrite;
- `escape_promote`, `ctor_inline`, `factory_inline`, for a **positional**
  reason: they rewrite the shape the verifiers after them read, and
  `check_order`'s first tier rule refuses an optional pass in that stretch;
- `self_tail_call`.

Two guards hold the classification to its word:

| Guard | Holds |
|---|---|
| `axle_sema/tests/transform_independence.rs` | identical diagnostics at the floor, over the whole corpus |
| `axle_cli`'s `opt_floor_equivalence` | identical exit code and stdout for every runnable sample, built at both levels |

### Agreement guards

Three more tests under `crates/2-sema/axle_sema/tests/` hold one property each
over every `compile_pass` sample:

| Test | Property |
|---|---|
| `every_read_local_is_bound.rs` | each local a body reads is one `HirBlock::bound_locals` names, so a pass moving code above a binder never carries a name above its declaration |
| `storage_agreement.rs` | every storage projection agrees with the expression's storage origin |
| `ownership_agreement.rs` | a destructor tears down an enum payload exactly when the final field plan proves its holder the only one |

## Diagnostics raised while lowering

Several diagnostics come from AST → HIR lowering, not from a blocking-check row,
so they do not appear in the stage-3 list in [the sequence](sequence.md):

| Code | Raised when |
|---|---|
| E0293 / E0294 | bounds analysis stamps them while lowering an index |
| E0030 | a trait call names a method outside the contract |
| E0719 / E0728 | call dispatch meets the wrong consumption verb: `await` on a `Thread`, `.join()` on a `Future<T>`, `await` on a plain value |
| E0707 | the lowering of `Deref` / `Cast` meets a raw-pointer op outside `unsafe` |

## Rows placed early for the shape they read

### Two stamps outside the analyses table

Two read-only analyses run **outside** `hir_analyses::run_all`, as rows of
earlier tables, because their matcher needs a pre-rewrite HIR shape:

| Stamp | Row of | Must run before |
|---|---|---|
| `returns_owned_string` | the pre-check table | `materialize_temps` hoists owned-string calls |
| `ffi_string_ownership` | the blocking table, last row | machine lowering rewrites `let x = <native call>` into a frame-field store |

Both still flip their `analyses_run` bit, so `assert_analyses_ran` holds.

Three **transforms** stand among the rows that close the pre-check table, for
the same reason: `upsert_idiom`, `string_acquire` and `materialize_temps`.

### `upsert_idiom`

`upsert_idiom::run` fuses a lookup followed by an insert on the same container
and the same key into a single probe plus a hit/miss branch.

It reads which of a container's methods play which part from the `@upsert("…")`
roles their author declared (`HirFunction::upsert_role`, `UpsertRole`), never
from a method name. A container defined in user code earns the fusion on the
same terms the stdlib's `HashMap` does.

It runs **before** `string_acquire`, so the key clone does not exist yet:
`string_acquire` then sees the insert already sitting in the miss arm and puts
the clone there, on the branch that keeps it. Running after would mean finding
the clone, moving it into a branch, and keeping its release in step.

### `string_acquire`

`string_acquire::run` wraps a container mutator's `string` argument in
`__string_clone` wherever the argument's source survives the call, and hands a
producer's buffer over bare.

| Position | Reason |
|---|---|
| after `returns_owned_string` | it reads that verdict |
| before `materialize_temps` | after the hoist a producer and a surviving name are both a `Local`, and the distinction it rests on is gone |
| before the blocking checks | the consumption it introduces is what `ownership::check` and `drop_insertion` see: the clone's result is the container's payload, the caller's binding is untouched |

**An exception's `message`.** The same rule serves the other holder that
releases a `string` with itself:

- A constructor argument stored there, directly or through `super(..)`, is
  handed over bare or copied.
- A view of the field (a read, or a local initialised from one) that leaves the
  handler is copied, wherever it sits in the leaving value: a branch, a block
  tail, an array element.

The details are in
[`../../codegen/lowering/catch-and-finally.md`](../../codegen/lowering/catch-and-finally.md#who-owns-the-message).

**A slot of an owned array.** A third leaving value is a `string` slot returned
out of an array the frame owns. Such an array is one of, each never rebound:

- an `own string[]` parameter;
- a local built at its declaration (`new string[n]`, a literal, a repeat, a
  concatenation);
- a local declared as a second name on one of those (`let w = words;`, followed
  along a chain of names).

Handed out as it is, the slot would still be the array's, so the exit would keep
the whole array and nobody would release it. Returned as a `__string_clone`, it
detaches, and the array is released with its frame
(`string_acquire/owned_arrays`). A slot of a borrowed array is the caller's
storage and is returned as it is.

**A named producer.** A named producer is handed over too, when three conditions
hold together:

1. the binding is declared in the *same block* from a producer;
2. it is read exactly once in the whole function, closure captures counted (via
   `HirExpr::local_reads`'s `visit_capture_source`);
3. it is never rewritten.

So `let k = build(); m.put(k, v);` allocates once, where a name that is read
again after the call still gets the copy.

The same-block test is the load-bearing one. Read-once counts syntax, not
executions, so a declaration hoisted out of the loop that consumes it would be
consumed across a back edge. What that produces is not a crash but
`ownership::check` raising E0505 on source the user was entitled to write.

The three conditions are pinned from all three sides by
`put_of_a_dying_name_hands_the_buffer_over.axle`, whose expected clone count is
exact.

### Promotion to the arena

`escape::promote_arena_allocations` is chained off `promote_stack_allocations`;
it is not a separate row or toggle. The two share one `OwnershipFacts` build and
the collector results (via the shared `OriginMap`), and would re-walk the
program if split.

## The layout an instantiation decides

`stdlib_class::instantiate` also decides the instance's **layout**, not only its
types.

A container template with exactly two fields of type `T[]` over a type parameter
(the property, not a field name) has that pair replaced by a single array of a
two-field `Entry` struct minted for the instantiation, when both substituted
element types are plain scalars (`instantiate::fuse_entries`). Key and value
then share a slot, and the container allocates and frees one buffer instead of
two.

| Case | Outcome |
|---|---|
| both element types are plain scalars | the pair is fused |
| a pointer-shaped element | declined: its array carries a per-element release, and a fused element would need one per field *inside* the element |
| a use of the pair the rewrite does not recognise | the instantiation stays struct-of-arrays |

Every use of the pair in every template body is checked against the shapes the
rewrite handles **before** anything is minted, so an unrecognised one never
leaves the instantiation half rewritten.

## What `record_exports` snapshots (workspace only)

After `register_names` and before `lower_bodies`, each crate's top-level items
are snapshotted into a `CrateExports` table the *next* crate in the dependency
order resolves against. The table is keyed by **name** and holds an **id**,
never a declaration site — which is what lets a re-export work with no schema
change. Private items are recorded as bare names too, so a dependent naming one
gets E0028 ("exists but is not `pub`") rather than E0036.

| Declaration | Recorded |
|---|---|
| `pub fn` | its `FunctionId`, under its own name |
| `pub class` / `struct` / `enum` / `trait` / `type` alias | its `TypeId`, under its own name |
| `pub` top-level global | its slot and type — a workspace lowers every crate into one program, so a dependent's `use dep::<name>` binds the declaring crate's own storage |
| `pub use dep::item;` | the leaf's id, under **the alias** |
| bare `use` | nothing — bringing a name into this file's scope says nothing about what the crate hands on |

A re-exported item is a foreign `FunctionId` sitting in the table exactly as a
local one does, so `resolve_crate_item` and the cross-crate `use` path resolve
the two identically.

The ordering the re-export arm depends on is already in place:
`register_names` (which runs `preregister_ids::on_use`) completes before
`record_exports`, so a leaf that resolved at all resolves here too — and one
that did not was reported at its own `use` line, re-exporting nothing being the
right answer for it.

## Why pre-check vs post-check

| Phase | Position | Reason |
|---|---|---|
| folding, escape promotion | **before** the safety walkers | they only narrow value shapes the walkers analyse against, and never invent an ownership edge |
| the trivial inliner | **after** the safety walkers | it can substitute a body that surfaces consume / borrow patterns the original `Call` never exposed; the walkers would then analyse shapes the user did not write |
| machine lowering | **between** the blocking checks and the post-check transforms | the checks must see the natural bodies (drop insertion's cleanups then travel through the frame rewrite), and `slot_class`, in post-check, must annotate the final coroutine machine shape |

Machine lowering is skipped when a blocking check errored, and on the LSP path:
hover wants source-shaped HIR, and the LSP never emits code.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Steps still called as driver statements (`string_array_release`, `drop_unemittable`, `machine_lowering`, the two `reach` verdicts, the three late trait checks) | Ordered by statements in `pipeline/program_run.rs`; the list is the allowlist of `check_pass_is_scheduled.sh` | Rows of a table, once a row can read the build's options and push errors |

## See also

- [`pre-passes.md`](pre-passes.md) — pre-pass detail (preregister + lower_declarations)
- [`config.md`](config.md) — `TransformsToggle` + `PipelineConfig` for LSP / opt-level
- [`../transforms/overview.md`](../transforms/overview.md) — pre/post split + pass list
- [`../checks/`](../checks/) — blocking walkers
- [`../analyses/`](../analyses/) — post-transform analyses
- [`../../overview/pipeline.md`](../../overview/pipeline.md) — sema's place in the whole pipeline
- [`sequence.md`](sequence.md) — every step, in order, with its refusal codes.
- [`blocking-checks.md`](blocking-checks.md) — the blocking stage, its rows and their `requires` edges.
