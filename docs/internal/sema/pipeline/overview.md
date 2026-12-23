# Sema pipeline — staged orchestration

**What.** The order in which sema runs its phases, from the AST to the stamped
HIR codegen reads: stdlib synthesis, pre-passes, lowering, blocking checks,
transforms, analyses.

**Why.** Each phase relies on an invariant the phase before it established: a
check must see the natural body, a transform must not run on a HIR a check
rejected, an optional rewrite must not change a verdict. The order is part of
the contract, not a tuning choice.

**How to read.** [The gates](#the-gates) is the whole sequence in one
diagram and [The sequence in full](#the-sequence-in-full) names every step. The
sections between and after explain the pass tables, the rows placed early, and
the blocking-check table.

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
| `axle_sema_passes/src/pipeline/program_run.rs` | the late phases: the tables, async lowering, invariants |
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
- again after each later step that can refuse (async lowering, the second reach verdict, the post-check transforms).

Refusals found before the lowering (the AST vetting) enter the same list on both
doors. The LSP door and the strict door therefore agree on what stops the passes.
The strict door simply returns before lowering.

```text
run_recovering()
 ├─ whole_order::report_if_invalid        (the table order, checked once per process)
 ├─ lower_all_crates → freeze             (stdlib synthesis, names, bodies, id freeze)
 └─ gate 1: no errors so far?
     ├─ pre-check transforms  ([native_launch → machine_clone, when code is emitted] → lent_arguments,
     │                         site_constructor → synth_destructors → bound_dispatch → object_sharing
     │                         → [crate_symbols, workspace only],
     │                         param_passing, for_of_range_end, const_fold … ctor_inline,
     │                         returns_owned_string → escape_analyse → escape_promote,
     │                         upsert_idiom → string_acquire
     │                         → returns_owned_string_after_acquire → materialize_temps)
     ├─ reach, first verdict  (a binary of several crates: drops the dependency bodies nothing reaches)
     ├─ blocking checks       (⟂ rows are mutating transforms; the last row stamps ffi_string_ownership)
     └─ gate 2: no errors after the blocking checks?
         ├─ string_array_release::run
         ├─ reach::drop_unemittable (carried library bodies codegen cannot lower)
         ├─ async lowering    (skipped when no code is emitted, e.g. LSP)
         ├─ gate 3: no errors after async lowering?
         ├─ reach, second verdict (a binary only: drops the bodies `main` cannot reach)
         ├─ gate 4: no errors after reach?
         ├─ post-check transforms
         ├─ gate 5: no errors after the post-check transforms?
         ├─ analyses          (hir_analyses::run_all)
         ├─ debug invariants  (debug builds only)
         └─ late trait checks (E0605/E0709 gated, E0610 always)
 └─ sort diagnostics on every exit path
```

No phase runs on a HIR a preceding step has rejected: gate 2 holds that for the
late phases, and gates 3 to 5 hold it between them.

The order is non-negotiable. Each step's position is justified by an invariant a
later step depends on, and each phase method states its reason in a doc comment.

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

## The sequence in full

```
┌────────────────────────────────────────────────────────────┐
│ 0. Stdlib synthesis (lower_all_crates)                     │
│    synthesize_prelude        (into shared `base` view;     │
│                               skips a name the program     │
│                               declares — see lowering/     │
│                               stdlib-class-synthesis.md)   │
│    synthesize_imports        (per crate, `use` graph)      │
│    synthesize_user_class_bases                             │
│    synth_declared_boxes, close_exception_hierarchy         │
├────────────────────────────────────────────────────────────┤
│ 1. Pre-passes (hir_builder/pre_passes/), per crate             │
│    preregister_ids          — reserve TypeId / FunctionId  │
│    preregister_signatures   — fn signatures, no bodies     │
│    preregister_field_layouts— flattened base-first field   │
│                               layout per user class        │
│    preregister_method_tables— name → overload table per    │
│                               class, so a call reaches a   │
│                               class declared further down  │
│    check_inheritance        — E0001 subclasses-Exception + │
│                               E0032, order-independent     │
│    preregister_inheritance  — every `extends Base : Trait` │
│                               clause onto its reserved slot│
│    (record_exports          — workspace only)              │
│    lower_declarations       — bodies → HIR                 │
│    freeze():                                               │
│      ctx.naming.ids.freeze()                               │
│      publish next_node_id high-water mark onto program     │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms                                    │
│    (hir_passes::transforms_schedule::run_pre_check)        │
│    native_launch, machine_clone (what each spawn runs;     │
│      only when code is emitted)                            │
│    → lent_arguments (who releases what a coroutine         │
│      borrows; stamps only)                                 │
│    → site_constructor (the ctor each compiler-built        │
│      allocation site runs)                                 │
│    → synth_destructors (field-freeing destructors:         │
│      fresh ids, after the freeze, before any check)        │
│    → bound_dispatch (a trait call with one body to run     │
│      is retargeted to that body)                           │
│    → object_sharing (which classes may have an instance    │
│      held by several owning places; stamps only)           │
│    → crate_symbols (workspace only: link_symbol, after     │
│      synth_destructors so a dependency's dtor is           │
│      crate-mangled too)                                    │
│    → param_passing (HirParameter::passing, lent `&place`)  │
│    → for_of_range_end (a range end read once, bound to a   │
│      `$for_range_end` local where it could change)         │
│    → const_fold                                            │
│    → peephole + abs_idiom + array_idioms                   │
│    → retention (stamps receiver_retention on each ctor)    │
│    → result_alias (stamps result_alias on every function)  │
│    → factory_inline                                        │
│    → ctor_inline                                           │
│    → returns_owned_string (string-return ownership)        │
│    → escape_analyse (stamps AllocEscape on every alloc)    │
│    → escape_promote = escape::promote_stack_allocations    │
│      (which chains escape::promote_arena_allocations)      │
│    → upsert_idiom (fuse a container's lookup + insert on   │
│      one key into one probe — before the clone exists,     │
│      so it need not move)                                  │
│    → string_acquire (clone a container element's or an     │
│      exception message's string where its source           │
│      survives — before the hoist erases producer vs. name) │
│    → returns_owned_string_after_acquire (the same stamp,   │
│      read again over the copies string_acquire added)      │
│    → materialize_temps (hoist owned-str temps)             │
├────────────────────────────────────────────────────────────┤
│ 3. Blocking checks + interleaved transforms                │
│    (pipeline/checks_schedule.rs — 42 table     │
│     rows: 30 read-only checks, 11 mutating transforms and  │
│     one closing stamp, run in declared order by the kernel │
│     Pipeline)                                              │
│    ⟂ window_proof           — withdraw each bounded-slot   │
│                               store the intervals prove    │
│    window_contract::check   — E0820 (a store left)         │
│    ⟂ payload_binder_move::run — stamp a binder that owns   │
│                               the scrutinee payload slot   │
│    ownership::check         — E0281/E0501/E0502/E0504/     │
│                               E0505/E0506/E0513            │
│    ⟂ own_arg_temps::run     — name an owned rvalue in      │
│                               argument position            │
│    ⟂ rebound_shared_params::run — bind a Shared<T> param   │
│                               the body stores into         │
│    ⟂ param_rc_convention::run — stamp Shared<T> param      │
│                                 refcount convention        │
│    ⟂ local_nullability::run — stamp whether a local can    │
│                               hold a null its type denies  │
│    ⟂ refcount_balance::run  — RefcountInc on alias         │
│    ⟂ shared_trait_call::run — one dispatcher per           │
│                               receiver trait and slot      │
│    ⟂ drop_insertion::run    — emit per-scope cleanup       │
│                               (RefcountDec / Free /        │
│                               FreeArray / DropArray /      │
│                               StringFree / MutexDestroy /  │
│                               StackDtor / DropOwnedObject /│
│                               DropEnumPayload / WeakDec)   │
│                               at every exit edge           │
│    ⟂ shared_trait_destroy::run — one release per trait     │
│    exception_check::check   — E0005 / E0014                │
│    flow::check              — E0001/E0008/E0009/E0010/     │
│                               E0013                        │
│    ctor_field_init::check   — E0740 / E0777                │
│    return_type::check       — E0001                        │
│    ⟂ return_widening::run   — widen return exprs           │
│    range_check::check       — E0517 / E0518                │
│    double_await::check      — E0510                        │
│    async_check::check       — E0721-E0726/E0729/E0767/E0769│
│    closeable_check::check   — E0511                        │
│    closure_capture::check   — E0734                        │
│    trait_edge_arity::check  — E0001 (trait clause arity)   │
│    trait_conformance::check — E0026 / E0029 / E0030        │
│    trait_qualified_members::check — E0801 / E0802          │
│    trait_redeclared_methods::check — E0803                 │
│    impl_target_shape::check — E0783 / E0784                │
│    impl_unsupported_call::check                            │
│    type_circuit::check      — E0001 (class/exception edge) │
│    enum_payload::check      — E0001 (unsupported payload)  │
│    nullable_repr::check     — E0001 (owning `T | null`)    │
│    shared_value_type::check — E0789 (`share` of a value)   │
│    extern_layout::check     — E0749 / E0750                │
│    catalogued_import::check — E0764                        │
│    bounded_foreign::check   — E0822                        │
│    unsupported_features::check  — E0700/E0701/E0705/       │
│                                   E0710-E0713              │
│    aggregate_equality::check — E0761                       │
│    carried_element_ops::check — E0804                      │
│    print_args::check        — E0775                        │
│    allocation_count::check  — E0762                        │
│    main_present::check      — E0001 (conditional)          │
│    ffi_string_ownership     — last row, a stamp:           │
│     HirLocal::owns_ffi_string, before async lowering can   │
│     hide the `let x = <native call>` shape                 │
├────────────────────────────────────────────────────────────┤
│ 3.6 (second gate passed) string_array_release::run — a     │
│     local `string[]`'s release becomes a per-slot free     │
│     where the scope owns them all;                         │
│     then reach::drop_unemittable — a carried library body  │
│     codegen cannot lower becomes a declaration             │
├────────────────────────────────────────────────────────────┤
│ 4a. Async lowering (lower_async, skipped with no code out) │
│     async_lowering::run — every `async fn` → coroutine     │
│                           state machine; calls → CoroCreate│
├────────────────────────────────────────────────────────────┤
│ 4b. Post-check transforms (run_post_check)                 │
│    inline_trivial → self_tail_call → const_fold_cleanup    │
│    → peephole_cleanup → safe_field_narrow → div_guard      │
│    → licm → cse                                            │
│    → dce → branch_outline → unzeroed_alloc                 │
│    → monotonic_break                                       │
│    → auto_vectorize → gather_prefetch → strength_reduce    │
│    → ptr_offset → slot_class                               │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (hir_analyses::run_all over the                │
│    hir_analyses/schedule.rs table; row type in             │
│    schedule_row.rs), in this order                         │
│    error_numbering                                         │
│    may_throw · tail_call · call_effects · purity           │
│    termination · cold_fn · arena_usage · nofree · ctor_init│
│    zero_init                                               │
│    loop_shape · alloc_routing · loop_arena_scope           │
│    trip_count · loop_unroll · len_source                   │
│    field_len · index_signedness                            │
│    scalar_signedness · range · bounds_dom                  │
│    bounds_redundancy · template_body · realloc_idiom       │
│    callee_writes                                           │
│    relational · accessor_shape · fault_lower               │
│    accessor_coalesce                                       │
│    narrowing_roundtrip                                     │
│    may_throw_post_fault · tail_call_post_fault             │
│    call_effects_post_fault                                 │
│    positive_range · loop_invariant_divisor                 │
│    main_signature · tail_expr · param_abi_attrs            │
│    param_ref_attrs · load_abi_attrs                        │
│    inline_decision · subclass_closure · trait_dispatch_rows│
│    thread_locality · trait_box_synth · trait_impl_closure  │
│    rtti_layout · field_inline · field_layout               │
│    shared_weak_usage · callee_writes_final                 │
│    loop_bounds_hoist                                       │
│    intrinsic_lowering · atomic_lowering · join_release     │
│    thread_result_release · abandoned_release               │
│    address_taken · call_convention · failure_record        │
│    return_pointer_claim · window_claims · nonneg_params    │
│    short_trip · unpredictable_branch                       │
│    array_count_check_downgrade · assume_utility            │
│    mersenne_modulo                                         │
│    access_bytes · field_receiver                           │
│    monitor_exclusion                                       │
│    hash_key_usage                                          │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants (assert_invariants, debug builds only) │
│    program.assert_well_formed / assert_analyses_ran        │
│    / validate_references                                   │
├────────────────────────────────────────────────────────────┤
│ 7. Late trait checks (every build; they need               │
│    trait_dispatch_rows)                                    │
│    value_trait_use::check — E0605, and                     │
│    trait_field_gate::check — E0709; both gated on          │
│    entry_point required && !is_stdlib_module               │
│    trait_handle_dispatch::check — E0610, ungated           │
└────────────────────────────────────────────────────────────┘
```

## Diagnostics raised while lowering

Several diagnostics come from AST → HIR lowering, not from a blocking-check row,
so they do not appear in the stage-3 list above:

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
| `ffi_string_ownership` | the blocking table, last row | async lowering rewrites `let x = <native call>` into a frame-field store |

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
| async lowering | **between** the blocking checks and the post-check transforms | the checks must see the natural bodies (drop insertion's cleanups then travel through the frame rewrite), and `slot_class`, in post-check, must annotate the final coroutine machine shape |

Async lowering is skipped when a blocking check errored, and on the LSP path:
hover wants source-shaped HIR, and the LSP never emits code.

## The blocking-check schedule

The blocking sequence is declared as data in
`pipeline/checks_schedule.rs`: forty-two table rows, executed in
**declared row order** by `axle_sema_kernel::pass::Pipeline`.

| Kind | Count | Rows |
|---|---:|---|
| read-only checks | 30 | listed in [The sequence in full](#the-sequence-in-full) |
| mutating transforms, marked `⟂` | 11 | `window_proof`, `payload_binder_move`, `own_arg_temps`, `rebound_shared_params`, `param_rc_convention`, `local_nullability`, `refcount_balance`, `shared_trait_call`, `drop_insertion`, `shared_trait_destroy`, `return_widening` |
| closing stamp | 1 | `ffi_string_ownership` |

- Each row's `requires` labels encode the ordering invariants.
- `Pipeline::try_new`, the sole constructor, verifies the declared order
  satisfies them in every build profile and never re-sorts, so the intermediate
  HIR downstream checks observe stays stable.
- The label *is* the pass id: there is no parallel enum to keep in sync, and a
  pinned-order unit test locks the exact chain.

### The interleaved transforms

The transforms sit inside the check block by design. They are listed here with
`exception_check`, which stands for the three checks placed after
`drop_insertion`: `async_check` and `closeable_check` require it too.

**`window_proof`** — `requires: []`, then `window_contract`
`requires: ["window_proof"]`: the first rows of the table.

- `window_proof` interprets every body that holds a store into a bounded slot
  the lowering could not prove (`RangeMode::Window`) and withdraws each one the
  intervals show to fit.
- It is a `Lower` row, not an optional one: it reads no optional pass's output,
  so a program is accepted or refused alike at `-O0`, at `-O1`, under
  `axle check` and in the editor.
- `window_contract` is the `Verify` row that follows it and refuses every store
  left (E0820).

Design: [`value-range.md`](../analyses/value-range.md#declared-windows--a-premise-and-its-proof).

**`payload_binder_move`** — `requires: []`, placed before `ownership`.

- Stamps which `match` payload binders take the scrutinee's union field.
- `ownership`'s refusal admits exactly the binders this stamp covers, so the
  stamp comes first.

**`rebound_shared_params`** — `requires: ["ownership"]`.

- Moves a `Shared<T>` parameter the body stores into onto an entry binding of
  its own (`var s = s;`, every naming of `s` retargeted), so its stores and its
  last value are balanced by the rules a local's already are.
- **After** `ownership`, which judges the body as written.
- **Before** `param_rc_convention`, which reads the binding's copy as a capture
  and keeps the parameter `Consumes`, and before `local_nullability`, which
  stamps the binding.

Design: [`shared-refcount.md`](../../memory/tiers/shared-refcount.md#a-parameter-the-callee-stores-into).

**`param_rc_convention`** — `requires: ["ownership", "rebound_shared_params"]`.

- Stamps each `Shared<T>` parameter's refcount calling convention (`Consumes`
  by default, `Borrows` when proven), so the balancer can skip the co-ownership
  inc of a `Borrows` slot.
- **After** `ownership::check` has settled the moves it reads (own vs borrow,
  escape shapes) and after the entry bindings exist.
- **Before** `refcount_balance`.

**`own_arg_temps`** — `requires: ["ownership"]`.

Binds an owned rvalue argument to a local. The release machinery recognises
every provenance of sole ownership in *initialiser* position, against a local,
so this is what lets it reach a value that would otherwise never become one:

- the `Shared<T>` handle under a method receiver's payload cast
  (`make().getVox(1)`), named so its count is given back;
- the call result a field is read from (`make().surface`), also inside the value
  stored into a place reached without acting, `+=` included;
- a struct value that owns storage;
- a `Shared<T> | null` call result (`list.get(i)` as a statement), whose count
  is owed whether or not the slot was empty.

It decides nothing about ownership itself. It runs after `ownership`, whose move
discipline the hoisted binding is then read under, and before `drop_insertion`,
whose vocabulary it widens.

**`local_nullability`** — `requires: ["ownership"]`.

- Stamps `HirLocal::nullability`, so a local bound from a zeroed `Shared<T>`
  slot stays `MaybeNull`.
- **Before** `refcount_balance` and `drop_insertion`, whose inc and dec of one
  binding must carry the same null guard.

**`refcount_balance`** —
`requires: ["param_rc_convention", "local_nullability"]`.

- **After** the convention and nullability stamps.
- **Before** `drop_insertion`, which then sees the balanced `RefcountInc` /
  `RefcountDec` pairs.

**`shared_trait_call`** — `requires: ["refcount_balance"]`.

- Synthesizes one `__axle_trait_call$<Trait>$<method>` per dispatched
  non-applied pair and rewrites the call sites to it, so codegen emits the tag
  `switch` once instead of once per site.
- Before `drop_insertion`, whose call graph it changes, and before the analyses,
  which run after this phase.

**`drop_insertion`** — `requires: ["refcount_balance"]`.

- Emits the per-scope cleanup at every exit edge.
- Releases the value an owned single-owner field store displaces, recorded in
  the same per-function table: refcounted slots are left to `refcount_balance`,
  and each displaced value and each final value is released once.
- It is the one transform that also pushes errors.

**`shared_trait_destroy`** — `requires: ["drop_insertion"]`.

- Synthesizes one `__axle_trait_destroy$<Trait>(object)` per released
  non-generic trait and rewrites its `DropTraitObject` sites to a call of it, so
  the teardown `switch` is emitted once per trait.
- A generic trait keeps the inline switch, its release being written over the
  instantiation.

**`exception_check`** — `requires: ["drop_insertion"]`.

- **After** `drop_insertion`, so the freshly-inserted decrement / free / dtor
  statements are counted in throw / exception propagation: a synthesised dtor
  can itself throw, and its cleanup edges must be present before propagation is
  verified.
- The edge is mechanical (`Pipeline::try_new` rejects any reorder that violates
  it), not merely a comment on the authored order.

**`return_widening`** — `requires: ["return_type"]`: widens return expressions
only once the return type has been validated.

### Gated rows

| Row | Runs only when | Why |
|---|---|---|
| `main_present` (`gate_main_present`) | `entry_point required && !is_stdlib_module` | stdlib modules and LSP / partial-edit analysis have no entry point to demand |
| `shared_trait_call`, `shared_trait_destroy` | `!flags.is_stdlib_module` | the stdlib's exported generic bodies are re-instantiated without the table |

A compilation that skips the two shared-dispatch rows (the stdlib build, and any
table-driven fixture) keeps the inline switch. That is why codegen's dispatchers
are a fallback, not the only lowering.

### `async_check`

One further `requires` edge orders the diagnostics without a hard data
dependency: `async_check requires: ["double_await", "drop_insertion"]`. It
groups the concurrency diagnostics and reads the cleanups `drop_insertion`
synthesised.

`async_check` settles E0767 off the shared call edges rather than off a body's
text:

- **Seeds and closure.** `axle_sema_facts::call::suspending` seeds the plain
  bodies whose own frame leaves it — an `await` anywhere in the body, a
  `spawn` argument's included — and closes the set over the caller edges, so
  the gate reads the same `from_hir` graph `may_throw` and `nofree` build.
- **Unnameable sites.** A second set rides the same edges for the sites the
  program cannot name — no frame holding one, or calling one, can be vouched
  for — while `frame_suspension` keeps answering not-suspending there, so an
  ordinary caller goes on calling through a function value.
- **Constructors.** A `new T(args)` runs a body on the caller's frame, so the
  allocation site is resolved through `HirExpr::allocation_ctor_type` and read
  through the same relation the graph is built with. A resolved callee whose
  body is `async` contributes no edge, and the per-site reader drops it for the
  same reason.

The full rule is
[`../../errors/codes/concurrency.md`](../../errors/codes/concurrency.md#e0767--the-async-reach).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Steps still called as driver statements (`string_array_release`, `drop_unemittable`, `async_lowering`, the two `reach` verdicts, the three late trait checks) | Ordered by statements in `pipeline/program_run.rs`; the list is the allowlist of `check_pass_is_scheduled.sh` | Rows of a table, once a row can read the build's options and push errors |

## See also

- [`pre-passes.md`](pre-passes.md) — pre-pass detail (preregister + lower_declarations)
- [`config.md`](config.md) — `TransformsToggle` + `PipelineConfig` for LSP / opt-level
- [`../transforms/overview.md`](../transforms/overview.md) — pre/post split + pass list
- [`../checks/`](../checks/) — blocking walkers
- [`../analyses/`](../analyses/) — post-transform analyses
- [`../../overview/pipeline.md`](../../overview/pipeline.md) — sema's place in the whole pipeline
