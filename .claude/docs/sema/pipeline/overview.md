# Sema pipeline — staged orchestration

`SemaPipeline` (in `hir_builder/pipeline/orchestrate.rs`) is the orchestrator; `build_with_ctx` (in `hir_builder/mod.rs`) is a one-line delegator to `SemaPipeline::new(ast, ctx, profiler).run()`. The pipeline module is split along the phase boundary: `pipeline/front.rs` holds the per-crate front half (stdlib synthesis, name registration, export recording, body lowering, crate-symbol mangling), `pipeline/orchestrate.rs` holds the late phases (schedules, async lowering, invariants). `run()` drives one method per phase behind two `errors.is_empty()` gates: the first guards the optimise/escape half (it runs only when lowering left no errors), the second guards async lowering + the post-check transforms + analyses + debug invariant asserts (they run only when the blocking checks then left no errors, so no phase ever runs on a HIR a check has already rejected). The order below is non-negotiable — every step's position is justified by an invariant a later step depends on. Each phase method carries a doc comment documenting that rationale.

The ordered sequences themselves (blocking checks, transforms, analyses) are authored as **schedule tables** run by the L0 kernel scheduler `axle_sema_kernel::pass::Schedule`: each row is a `PassEntry { label, requires, gate, run, on_ran }`, `Schedule::try_new` rejects a table whose `requires` labels are unmet or duplicated (in every build profile — a malformed table surfaces as the internal diagnostic `SemanticError::pass_schedule_invalid` via `hir_shared::schedule_report` instead of running out of order), and `Schedule::run` executes in declared order, never re-sorting.

A single-crate build wraps its one `Program` as a `CrateFront` with `CrateId::ROOT`; the workspace entry point (`build_workspace_with_opts` → `SemaPipeline::new_workspace`) runs the same loop body over N dependency-ordered crates sharing one id-space.

```
┌────────────────────────────────────────────────────────────┐
│ 0. Stdlib synthesis (lower_all_crates)                     │
│    synthesize_prelude        (into shared `base` view)     │
│    synthesize_imports        (per crate, `use` graph)      │
│    synthesize_user_class_bases                             │
├────────────────────────────────────────────────────────────┤
│ 1. Pre-passes (hir_builder/passes/), per crate             │
│    preregister_ids          — reserve TypeId / FunctionId  │
│    preregister_signatures   — fn signatures, no bodies     │
│    preregister_field_layouts— flattened base-first field   │
│                               layout per user class        │
│    check_inheritance        — E0001 subclasses-Exception + │
│                               E0032 cycle, order-independent│
│    (record_exports          — workspace only)              │
│    lower_declarations       — bodies → HIR                 │
│    freeze():                                               │
│      ctx.naming.ids.freeze()                               │
│      publish next_node_id high-water mark onto program     │
│    synth_dtor::run          — synthesised field-freeing    │
│                               destructors (fresh ids, post-│
│                               freeze, before any check)    │
│    prim_bound_dispatch::run — retarget primitive-receiver  │
│                               TraitMethod calls to static  │
│                               impl Self bodies             │
│    (stamp_crate_symbols     — workspace only: link_name;   │
│                               runs after synth_dtor so a   │
│                               dependency-crate dtor is     │
│                               crate-mangled too)           │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms                                    │
│    (hir_passes::transforms_schedule::run_pre_check)        │
│    const_fold                                              │
│    → peephole + abs_idiom + array_idioms                   │
│    → ctor_inline                                           │
│    → escape::promote_stack_allocations                     │
│      (which chains escape::promote_arena_allocations)      │
│    Plus, run directly by orchestrate::run before checks:   │
│    returns_owned_string::compute  (string-return ownership)│
│    upsert_idiom::run        (fuse a container's lookup +   │
│                              insert on one key into one    │
│                              probe — before the clone      │
│                              exists, so it need not move)  │
│    container_acquire::run   (clone a container element's   │
│                              string arg where its source   │
│                              survives — before the hoist   │
│                              erases producer vs. name)     │
│    materialize_temps::run         (hoist owned-str temps)  │
├────────────────────────────────────────────────────────────┤
│ 3. Blocking checks + interleaved transforms                │
│    (hir_builder/pipeline/checks_schedule.rs — 18 schedule  │
│     rows: 13 read-only checks + 5 mutating transforms,     │
│     run in declared order by the kernel Schedule)          │
│    ownership::check         — E0281/E0501/E0504/E0505/     │
│                               E0506/E0508/E0513             │
│    ⟂ param_rc_convention::run — stamp Shared<T> param      │
│                                 refcount convention        │
│    ⟂ refcount_balance::run  — RefcountInc on alias         │
│    ⟂ field_reclaim::run     — reclaim superseded owned     │
│                               slot before reassignment     │
│    ⟂ drop_insertion::run    — emit per-scope cleanup       │
│                               (RefcountDec / Free /        │
│                               FreeArray / DropArray /      │
│                               StringFree / MutexDestroy /  │
│                               StackDtor / DropOwnedObject /│
│                               DropEnumPayload / WeakDec)   │
│                               at every exit edge           │
│    exception_check::check   — E0005 / E0014                │
│    flow::check              — E0001/E0008/E0009/E0010/     │
│                               E0013                         │
│    ctor_field_init::check   — E0740                        │
│    return_type::check       — E0001                        │
│    ⟂ return_widening::run   — widen return exprs           │
│    range_check::check       — E0517 / E0518               │
│    double_await::check      — E0510                        │
│    async_check::check       — E0721-E0726 / E0729          │
│    closeable_check::check   — E0511 / E0014                │
│    closure_capture::check   — E0734                        │
│    trait_conformance::check — E0026 / E0029 / E0030        │
│    unsupported_features::check  — E0700/E0701/E0703/E0705/ │
│                                   E0710-E0713              │
│    main_present::check      — E0001 (conditional)          │
├────────────────────────────────────────────────────────────┤
│ 3.5 ffi_string_ownership::compute                          │
│     (stamps HirLocal::owns_ffi_string before async         │
│      lowering can hide the `let x = <native call>` shape)  │
├────────────────────────────────────────────────────────────┤
│ 4a. Async lowering (lower_async, gated on inline_trivial)  │
│     async_lowering::run — every `async fn` → coroutine     │
│                           state machine; calls → CoroCreate│
├────────────────────────────────────────────────────────────┤
│ 4b. Post-check transforms (run_post_check)                 │
│    inline_trivial → self_tail_call → const_fold_cleanup    │
│    → peephole_cleanup → safe_field_narrow → licm → cse     │
│    → dce → uninit_alloc → monotonic_break → auto_vectorize │
│    → strength_reduce → slot_class                          │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (hir_analyses::run_all over the                │
│    hir_analyses/schedule.rs table), in this order          │
│    may_throw · tail_call · call_effects · purity           │
│    termination · cold_fn · arena_usage · nofree · ctor_init│
│    zero_init · loop_shape · alloc_routing · loop_arena_scope│
│    loop_unroll · len_source · buf_count · index_signedness │
│    scalar_signedness · div_guard · range · bounds_dom      │
│    bounds_redundancy · template_body · realloc_idiom       │
│    relational · accessor_shape · fault_lower               │
│    positive_range · loop_invariant_divisor                 │
│    main_signature · tail_expr · param_abi_attrs            │
│    param_ref_attrs · load_abi_attrs                        │
│    inline_decision · subclass_closure · trait_dispatch_rows      │
│    thread_locality · trait_box_synth · trait_impl_closure  │
│    rtti_layout · shared_weak_usage · loop_bounds_hoist     │
│    intrinsic_lowering · address_taken · nonneg_params      │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants (assert_invariants, debug builds only) │
│    program.assert_well_formed / assert_analyses_ran        │
│    / validate_references                                   │
│    then value_trait_use::check — E0605, gated              │
│    require_main && !is_stdlib_module (needs trait_dispatch_rows) │
└────────────────────────────────────────────────────────────┘
```

Several diagnostics are raised during AST→HIR lowering rather than by a blocking-check pass, so they do not appear in the stage-3 list above: bounds analysis stamps E0293 / E0294 while lowering an index; a trait call to a method outside the contract raises E0030; the two-worlds verb mismatch raises E0719 / E0728 during call dispatch; and a raw-pointer op outside `unsafe` raises E0707 in the lowering of `Deref` / `Cast`.

Two read-only analyses run **outside** `hir_analyses::run_all`, earlier in
`orchestrate::run`, because their matcher needs a pre-rewrite HIR shape:
`returns_owned_string::compute` (before `materialize_temps` hoists owned-string
calls) and `ffi_string_ownership::compute` (before async lowering rewrites
`let x = <native call>` into a frame-field store). Both still flip their
`analyses_run` bit so `assert_analyses_ran` holds.

Two **transforms** run there for the same reason.

`upsert_idiom::run` fuses a lookup followed by an insert on the same container
and the same key into a single probe plus a hit/miss branch. It reads which of a
container's methods play which part from the `@upsert("…")` roles their author
declared (`HirFunction::upsert_role`, `UpsertRole`) — never from a method name,
so a container defined in user code earns the fusion on the same terms the
stdlib's `HashMap` does. It runs **before** `container_acquire` so the key clone
does not exist yet: `container_acquire` then sees the insert already sitting in
the miss arm and puts the clone there, on the branch that keeps it. Running after
instead would mean finding the clone, moving it into a branch, and keeping its
release in step.

`container_acquire::run` wraps a
container mutator's `string` argument in `__string_clone` wherever the argument's
source survives the call, and hands a producer's buffer over bare. It reads
`returns_owned_string`'s verdict, so it follows it; and it must precede
`materialize_temps`, because after the hoist a producer and a surviving name are
both a `Local` and the distinction it rests on is gone. It also precedes the
blocking checks, so the consumption it introduces is what `ownership::check` and
`drop_insertion` see — the clone's result is the container's payload, the
caller's binding is untouched.

`stdlib_class::instantiate` also decides the instance's **layout**, not only its
types. A container template with exactly two fields of type `T[]` over a type
parameter — the property, not a field name — has that pair replaced by a single
array of a two-field `Entry` struct minted for the instantiation, when both
substituted element types are plain scalars
(`instantiate::fuse_entries`). Key and value then share a slot, and the container
allocates and frees one buffer instead of two. A pointer-shaped element declines:
its array carries a per-element release, and a fused element would need one per
field *inside* the element. Every use of the pair in every template body is
checked against the shapes the rewrite handles **before** anything is minted, so
an unrecognised one leaves the instantiation struct-of-arrays rather than half
rewritten.

A **named** producer is handed over too, when three conditions hold together: the
binding is declared in the *same block* from a producer, is read exactly once in
the whole function (closure captures counted, via
`collect_local_reads`'s `visit_capture_source`), and is never rewritten. So
`let k = build(); m.put(k, v);` allocates once, where a name that is read again
after the call still gets the copy. The same-block test is the load-bearing one:
read-once counts syntax, not executions, so a declaration hoisted out of the loop
that consumes it would be consumed across a back edge — and what that produces is
not a crash but `ownership::check` raising E0505 on source the user was entitled
to write. The three conditions are pinned from all three sides by
`put_of_a_dying_name_hands_the_buffer_over.axle`, whose expected clone count is
exact.

## Why pre-check vs post-check

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` never exposed. Inlining must therefore **follow** the safety walkers, otherwise the walkers would analyse against shapes the user did not write. Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against — they never invent new ownership edges.

Async lowering sits **between** the blocking checks and the post-check transforms: the checks must see the natural bodies (drop-insertion's cleanups then travel through the frame rewrite), and `slot_class` (in post-check) must annotate the final coroutine machine shape. It is skipped when a blocking check errored, and on the LSP path (hover wants source-shaped HIR; the LSP never codegens).

## The blocking-check schedule

The blocking sequence is declared as data in `hir_builder/pipeline/checks_schedule.rs`: eighteen schedule rows — thirteen read-only checks plus five interleaved mutating transforms (`param_rc_convention`, `refcount_balance`, `field_reclaim`, `drop_insertion`, `return_widening`, each marked `⟂`) — executed in **declared row order** by `axle_sema_kernel::pass::Schedule`. Each row's `requires` labels encode the ordering invariants; `Schedule::try_new` (the sole constructor) verifies the declared order satisfies them in every build profile and never re-sorts, so the intermediate HIR downstream checks observe stays stable. The label *is* the pass id — there is no parallel enum to keep in sync — and a pinned-order unit test locks the exact chain.

The five interleaved transforms sit inside the check block by design :

- `param_rc_convention` `requires: ["ownership"]`: runs **after** `ownership::check` has settled the moves it reads (own vs borrow, escape shapes) and **before** `refcount_balance`, stamping each `Shared<T>` parameter's refcount calling convention (`Consumes` default / proven `Borrows`) so the balancer can skip the co-ownership inc of a `Borrows` slot.
- `refcount_balance` `requires: ["param_rc_convention"]`: runs **after** the convention stamp and **before** `field_reclaim` / `drop_insertion` (so they see the balanced `RefcountInc` / `RefcountDec` pairs).
- `field_reclaim` `requires: ["refcount_balance"]`: reclaims the superseded value of an owned single-owner slot before a reassignment overwrites it — after `ownership` (E0513 single-owner fill established) and `refcount_balance` (refcounted slots left untouched), before `drop_insertion` whose scope-exit / destructor frees release each slot's *final* value (a disjoint set from the superseded values, so nothing is freed twice).
- `drop_insertion` `requires: ["field_reclaim"]`: runs **after** `field_reclaim`, emitting the per-scope cleanup at every exit edge. It is the one transform that also pushes errors.
- `exception_check` `requires: ["drop_insertion"]`: runs **after** `drop_insertion`, so the freshly-inserted decrement / free / dtor statements are counted in throw / exception propagation — a synthesised dtor can itself throw, and its cleanup edges must be present before propagation is verified. The edge is mechanical (`Schedule::try_new` rejects any reorder that violates it), not merely a comment on the authored order.
- `return_widening` `requires: ["return_type"]`: widens return expressions only once the return type has been validated.

One further `requires` edge orders the diagnostics without a hard data dependency: `async_check requires: ["double_await"]` (groups the concurrency diagnostics).

`main_present` is the one gated row (`gate_main_present`): it executes only when `require_main && !is_stdlib_module`, so stdlib modules and LSP / partial-edit analysis skip it.

`escape::promote_arena_allocations` is chained off `promote_stack_allocations` rather than exposed as a separate transform row / toggle — the two passes share one `OwnershipFacts` build and the collector results (via the shared `OriginMap`) and would re-walk the program redundantly if split.

## See also

- [`pre-passes.md`](pre-passes.md) — pre-pass detail (preregister + lower_declarations)
- [`config.md`](config.md) — `TransformsToggle` + `PipelineConfig` for LSP / opt-level
- [`../transforms/overview.md`](../transforms/overview.md) — pre/post split + pass list
- [`../checks/`](../checks/) — blocking walkers
- [`../analyses/`](../analyses/) — post-transform analyses
- [`../../overview/pipeline.md`](../../overview/pipeline.md) — sema's place in the whole pipeline
