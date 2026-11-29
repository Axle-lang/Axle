# Sema pipeline — staged orchestration

**What.** The order in which sema runs its phases, from the AST to the stamped
HIR codegen reads: stdlib synthesis, pre-passes, lowering, blocking checks,
transforms, analyses. **Why.** Each phase relies on an invariant the phase
before it established (a check must see the natural body, a transform must not
run on a HIR a check rejected, an optional rewrite must not change a verdict),
so the order is part of the contract, not a tuning choice. **How to read.** The
diagram in the Gating paragraph below is the whole sequence; the sections after it
explain the two gates, the tier rules that make a pass removable, and the
blocking-check table.

`SemaPipeline` (in `hir_builder/pipeline/orchestrate.rs`) is the orchestrator. Its public entry is `build_with_ctx` (in `hir_builder/api.rs`), which delegates to `SemaPipeline::new(ast, ctx, profiler).run()`.

**Module split:** `pipeline/front.rs` holds the per-crate front half (stdlib synthesis, name registration, body lowering) and `pipeline/exports.rs` the export recording and crate-symbol mangling; `pipeline/orchestrate.rs` holds the driver (lower, freeze, gate) and `pipeline/clean_program.rs` the late phases (schedules, async lowering, invariants).

**Pre-lowering.** `vet_and_select` (in `hir_builder/api.rs`) runs over the unfiltered AST:
`passes::annotation_check::check` holds every `@<name>` to its spec through the
kernel's annotation engine — an unknown name (E0011), a known one off its sites
(E0012), a missing or unknown value (E0011), a malformed or contradictory one
— a second `@target` or `@upsert` among them (E0001) — then `passes::target_filter::apply` drops what `@target`
excludes; a misspelled annotation is wrong on every target. See
[`../../errors/codes/types-and-members.md`](../../errors/codes/types-and-members.md)
and [`../../overview/ports.md`](../../overview/ports.md).

**Gating.** `run()` is a thin wrapper over `run_recovering()`, the driver. The
driver always returns the lowered HIR together with its diagnostics (the LSP
needs the HIR even when a file does not compile), and `run()` turns a
non-empty diagnostic list into `Err`. Name registration always runs. Two
`errors.is_empty()` gates guard everything after it:

```text
run_recovering()
 ├─ whole_order::report_if_invalid        (the table order, checked once per process)
 ├─ lower_all_crates → freeze             (stdlib synthesis, names, bodies, id freeze)
 └─ gate 1: no errors so far?
     ├─ site_constructor → synth_dtor → bound_dispatch → object_sharing → [stamp_crate_symbols, workspace only]
     ├─ pre-check transforms  (param_passing, for_of_range_end, const_fold … escape_promote)
     ├─ returns_owned_string → upsert_idiom → string_acquire → returns_owned_string → materialize_temps
     ├─ reach, first verdict  (a binary of several crates: drops the dependency bodies nothing reaches)
     ├─ blocking checks       (36 rows, ⟂ rows are mutating transforms)
     ├─ ffi_string_ownership::compute
     └─ gate 2: no errors after the blocking checks?
         ├─ ffi_string_ownership::compute_array_elems
         ├─ async lowering    (skipped when no code is emitted, e.g. LSP)
         ├─ reach, second verdict (a binary only: drops the bodies `main` cannot reach)
         ├─ post-check transforms
         ├─ analyses          (hir_analyses::run_all)
         ├─ debug invariants  (debug builds only)
         └─ late trait checks (E0605/E0709 gated, E0610 always)
 └─ sort diagnostics on every exit path
```

Gate 2 is the one that guarantees the late phases never see a HIR a blocking
check has rejected. No phase ever runs on a HIR a preceding check has rejected. The order below is non-negotiable — each step's position is justified by an invariant a later step depends on. Each phase method documents its rationale in a doc comment.

The ordered sequences themselves (blocking checks, transforms, analyses) are authored as **pass tables** run by the L0 kernel driver `axle_sema_kernel::pass::Pipeline`: each row is a `PipelineEntry { label, tier, requires, provides, forbids, gate, pass, on_ran }`, `Pipeline::try_new` rejects a table whose edges are unmet or duplicated (in every build profile — a malformed table surfaces as the internal diagnostic `SemanticError::pass_schedule_invalid` via `axle_sema::pass::report` instead of running out of order), and execution follows the declared order, never re-sorting.

Each row declares a **`PassTier`** — what it is permitted to do — and `check_order` enforces the two rules stated over that axis: no `Optimise` row precedes a `Verify` row, and no `Verify` / `Lower` row `requires` an `Optimise` row. The second is what makes an optional pass genuinely removable: if mandatory work reads what an optional pass produced, disabling it removes a fact rather than a refinement. A row's `pass` is built by an adapter that matches its tier (`VerifyPass` for a check; `RewritePass` or `FnPass` for a transform), so the tier is structural rather than a label — a check is a `VerifyPass`, whose body takes `&HirProgram`, so a check that tried to rewrite the program would not compile.

**What a rewrite destroys.** A row that rewrites the HIR declares which derived
facts it spoils (`axle_sema::pass::facts::FactSet`), and the driver applies the
declaration — the pass never holds it, so there is no call to omit. One fact so
far, `SemaFact::DropPlan`: the scope-exit cleanups match the allocations they
were chosen for. `drop_insertion` publishes it through its row's `on_ran`; the
rows that move where a binding's storage lives (`escape_analyse`, `escape_promote`,
`factory_inline`, `ctor_inline`, `array_idioms`, and `const_fold` when a fold
freezes an allocation's count) declare it destroyed. Applying an invalidation **clears**, it does not recompute,
so clearing before the producer costs nothing and clearing after it leaves the
bit false to the end of sema, where `HirProgram::assert_analyses_ran` names it —
instead of the program freeing a frame address.

**The `-O0` floor.** `AnalyzeOptions::optional_passes` (threaded from the CLI's `OptLevel::enables_hir_transforms`) decides whether the `Optimise` transforms run at all. `-O0` keeps only what `Transform::tier` classifies `Lower`; `-O1` and above run the full set. Two guards hold the classification to its word: `axle_sema/tests/transform_independence.rs` (identical diagnostics at the floor, over the whole corpus) and `axle_cli`'s `opt_floor_equivalence` (identical exit code + stdout for every runnable sample, built at both levels). The `Lower` transforms are `param_passing`, `escape_analyse` (it stamps the escape verdict `drop_insertion` reads — a fact, not a rewrite), `escape_promote`, `ctor_inline`, `factory_inline` and `self_tail_call`, each with its reason at the verdict. The middle three carry a **positional** one: they rewrite the shape the verifiers after them read, and `check_order`'s first tier rule refuses an optional pass in that stretch.

**Agreement guards.** Three more tests under `crates/2-sema/axle_sema/tests/` hold one property each over every `compile_pass` sample: `every_read_local_is_bound.rs` (each local a body reads is one `HirBlock::bound_locals` names, so a pass moving code above a binder never carries a name above its declaration), `storage_agreement.rs` (every storage projection agrees with the expression's storage origin) and `ownership_agreement.rs` (a destructor tears down an enum payload exactly when the final field plan proves its holder the only one).

A single-crate build wraps its one `Program` as a `CrateFront` with `CrateId::ROOT`; the workspace entry point (`build_workspace_with_opts` → `SemaPipeline::new_workspace`) runs the same loop body over N dependency-ordered crates sharing one id-space.

```
┌────────────────────────────────────────────────────────────┐
│ 0. Stdlib synthesis (lower_all_crates)                     │
│    synthesize_prelude        (into shared `base` view;     │
│                               skips a name the program     │
│                               declares — see lowering/     │
│                               stdlib-class-synthesis.md)   │
│    synthesize_imports        (per crate, `use` graph)      │
│    synthesize_user_class_bases                             │
├────────────────────────────────────────────────────────────┤
│ 1. Pre-passes (hir_builder/passes/), per crate             │
│    preregister_ids          — reserve TypeId / FunctionId  │
│    preregister_signatures   — fn signatures, no bodies     │
│    preregister_field_layouts— flattened base-first field   │
│                               layout per user class        │
│    preregister_method_tables— name → overload table per    │
│                               class, so a call reaches a   │
│                               class declared further down  │
│    check_inheritance        — E0001 subclasses-Exception + │
│                               E0032 cycle, order-independent│
│    preregister_inheritance  — every `extends Base : Trait` clause │
│                               onto its reserved slot       │
│    (record_exports          — workspace only)              │
│    lower_declarations       — bodies → HIR                 │
│    freeze():                                               │
│      ctx.naming.ids.freeze()                               │
│      publish next_node_id high-water mark onto program     │
│    synth_dtor::run          — synthesised field-freeing    │
│                               destructors (fresh ids, post-│
│                               freeze, before any check)    │
│    bound_dispatch::run — retarget calls with one body   │
│                               TraitMethod calls to static  │
│                               impl block bodies             │
│    object_sharing::run — which classes may have an      │
│                               instance held by several     │
│                               owning places (stamps only)  │
│    (stamp_crate_symbols     — workspace only: link_symbol;   │
│                               runs after synth_dtor so a   │
│                               dependency-crate dtor is     │
│                               crate-mangled too)           │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms                                    │
│    (hir_passes::transforms_schedule::run_pre_check)        │
│    param_passing (HirParameter::passing, lent `&place`)    │
│    → for_of_range_end (a range end read once, bound to a   │
│      `$for_range_end` local where it could change)         │
│    → const_fold                                            │
│    → peephole + abs_idiom + array_idioms                   │
│    → retention (stamps receiver_retention on each ctor)    │
│    → result_alias (stamps result_alias on every function)  │
│    → factory_inline                                        │
│    → ctor_inline                                           │
│    → escape_analyse (stamps AllocEscape on every alloc)    │
│    → escape_promote = escape::promote_stack_allocations    │
│      (which chains escape::promote_arena_allocations)      │
│    Plus, run directly by clean_program before checks:      │
│    returns_owned_string::compute  (string-return ownership)│
│    upsert_idiom::run        (fuse a container's lookup +   │
│                              insert on one key into one    │
│                              probe — before the clone      │
│                              exists, so it need not move)  │
│    string_acquire::run      (clone a container element's   │
│                              or an exception message's     │
│                              string where its source       │
│                              survives — before the hoist   │
│                              erases producer vs. name)     │
│    materialize_temps::run         (hoist owned-str temps)  │
├────────────────────────────────────────────────────────────┤
│ 3. Blocking checks + interleaved transforms                │
│    (hir_builder/pipeline/checks_schedule.rs — 41 table     │
│     rows: 30 read-only checks + 11 mutating transforms,    │
│     run in declared order by the kernel Pipeline)          │
│    ⟂ window_proof::run      — withdraw each bounded-slot   │
│                               store the intervals prove    │
│    window_contract::check   — E0820 (a store left)         │
│    payload_binder_move::run — stamp a binder that owns     │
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
│                               E0013                         │
│    ctor_field_init::check   — E0740 / E0777                │
│    return_type::check       — E0001                        │
│    ⟂ return_widening::run   — widen return exprs           │
│    range_check::check       — E0517 / E0518               │
│    double_await::check      — E0510                        │
│    async_check::check       — E0721-E0726/E0729/E0767/E0769│
│    closeable_check::check   — E0511                        │
│    closure_capture::check   — E0734                        │
│    edge_arity::check        — E0001 (trait clause arity)   │
│    trait_conformance::check — E0026 / E0029 / E0030        │
│    impl_method_ambiguity::check — E0785                    │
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
│    print_args::check        — E0775                        │
│    allocation_count::check  — E0762                        │
│    main_present::check      — E0001 (conditional)          │
├────────────────────────────────────────────────────────────┤
│ 3.5 ffi_string_ownership::compute                          │
│     (stamps HirLocal::owns_ffi_string before async         │
│      lowering can hide the `let x = <native call>` shape)  │
├────────────────────────────────────────────────────────────┤
│ 3.6 (second gate passed) ffi_string_ownership::            │
│     compute_array_elems — a local `string[]`'s release     │
│     becomes a per-slot free where the scope owns them all  │
├────────────────────────────────────────────────────────────┤
│ 4a. Async lowering (lower_async, skipped with no code out) │
│     async_lowering::run — every `async fn` → coroutine     │
│                           state machine; calls → CoroCreate│
├────────────────────────────────────────────────────────────┤
│ 4b. Post-check transforms (run_post_check)                 │
│    inline_trivial → self_tail_call → const_fold_cleanup    │
│    → peephole_cleanup → safe_field_narrow → div_guard      │
│    → licm → cse                                            │
│    → dce → branch_outline → unzeroed_alloc → monotonic_break │
│    → auto_vectorize → gather_prefetch → strength_reduce    │
│    → ptr_offset → slot_class                                │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (hir_analyses::run_all over the                │
│    hir_analyses/schedule.rs table; row type in             │
│    schedule_row.rs), in this order                         │
│    error_numbering                                         │
│    may_throw · tail_call · call_effects · purity           │
│    termination · cold_fn · arena_usage · nofree · ctor_init│
│    zero_init                                               │
│    loop_shape · alloc_routing · loop_arena_scope            │
│    trip_count · loop_unroll · len_source                  │
│    field_len · index_signedness                           │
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
│    inline_decision · subclass_closure · trait_dispatch_rows      │
│    thread_locality · trait_box_synth · trait_impl_closure  │
│    rtti_layout · field_inline · field_layout              │
│    shared_weak_usage · callee_writes_final                │
│    loop_bounds_hoist                                       │
│    intrinsic_lowering · atomic_lowering · join_release     │
│    thread_result_release · abandoned_release               │
│    address_taken · call_convention · failure_record        │
│    window_claims · nonneg_params                           │
│    short_trip · unpredictable_branch                       │
│    array_count_check_downgrade · assume_utility                 │
│    mersenne_modulo                                         │
│    access_bytes · field_receiver                           │
│    monitor_exclusion                                       │
│    hash_key_usage                                          │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants (assert_invariants, debug builds only) │
│    program.assert_well_formed / assert_analyses_ran        │
│    / validate_references                                   │
├────────────────────────────────────────────────────────────┤
│ 7. Late trait checks (every build; need trait_dispatch_rows)│
│    value_trait_use::check — E0605, and                     │
│    trait_field_gate::check — E0709; both gated on          │
│    entry_point required && !is_stdlib_module                 │
│    trait_handle_dispatch::check — E0610, ungated           │
└────────────────────────────────────────────────────────────┘
```

Several diagnostics are raised during AST→HIR lowering rather than by a blocking-check pass, so they do not appear in the stage-3 list above: bounds analysis stamps E0293 / E0294 while lowering an index; a trait call to a method outside the contract raises E0030; the wrong consumption verb raises E0719 / E0728 during call dispatch (`await` on a `Thread`, `.join()` on a `Future<T>`, `await` on a plain value); and a raw-pointer op outside `unsafe` raises E0707 in the lowering of `Deref` / `Cast`.

Two read-only analyses run **outside** `hir_analyses::run_all`, earlier in
`clean_program`, because their matcher needs a pre-rewrite HIR shape:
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
stdlib's `HashMap` does. It runs **before** `string_acquire` so the key clone
does not exist yet: `string_acquire` then sees the insert already sitting in
the miss arm and puts the clone there, on the branch that keeps it. Running after
instead would mean finding the clone, moving it into a branch, and keeping its
release in step.

`string_acquire::run` wraps a
container mutator's `string` argument in `__string_clone` wherever the argument's
source survives the call, and hands a producer's buffer over bare. It reads
`returns_owned_string`'s verdict, so it follows it; and it must precede
`materialize_temps`, because after the hoist a producer and a surviving name are
both a `Local` and the distinction it rests on is gone. It also precedes the
blocking checks, so the consumption it introduces is what `ownership::check` and
`drop_insertion` see — the clone's result is the container's payload, the
caller's binding is untouched.

The same rule serves the other holder that releases a `string` with itself: an
exception's `message`.
- A constructor argument stored there, directly or through `super(..)`, is
  handed over bare or copied.
- A view of the field (a read, or a local initialised from one) that leaves the
  handler is copied, wherever it sits in the leaving value: a branch, a block
  tail, an array element.

The details are in
[`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md#who-owns-the-message).

A third leaving value is a `string` slot returned out of an array the frame owns: an
`own string[]` parameter, a local built at its declaration (`new string[n]`, a literal, a
repeat, a concatenation), or a local declared as a second name on one of those
(`let w = words;`, followed along a chain of names), each never rebound. Handed out as it is,
the slot would still be
the array's, so the exit would keep the whole array and nobody would release it; returned as
a `__string_clone`, it detaches, and the array is released with its frame
(`string_acquire/owned_arrays`). A slot of a borrowed array is the caller's storage and is
returned as it is.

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
`HirExpr::local_reads`'s `visit_capture_source`), and is never rewritten. So
`let k = build(); m.put(k, v);` allocates once, where a name that is read again
after the call still gets the copy. The same-block test is the load-bearing one:
read-once counts syntax, not executions, so a declaration hoisted out of the loop
that consumes it would be consumed across a back edge — and what that produces is
not a crash but `ownership::check` raising E0505 on source the user was entitled
to write. The three conditions are pinned from all three sides by
`put_of_a_dying_name_hands_the_buffer_over.axle`, whose expected clone count is
exact.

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

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` never exposed. Inlining must therefore **follow** the safety walkers, otherwise the walkers would analyse against shapes the user did not write. Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against — they never invent new ownership edges.

Async lowering sits **between** the blocking checks and the post-check transforms: the checks must see the natural bodies (drop-insertion's cleanups then travel through the frame rewrite), and `slot_class` (in post-check) must annotate the final coroutine machine shape. It is skipped when a blocking check errored, and on the LSP path (hover wants source-shaped HIR; the LSP never codegens).

## The blocking-check schedule

The blocking sequence is declared as data in `hir_builder/pipeline/checks_schedule.rs`: forty-one table rows — thirty read-only checks plus eleven interleaved mutating transforms (`window_proof`, `payload_binder_move`, `own_arg_temps`, `rebound_shared_params`, `param_rc_convention`, `local_nullability`, `refcount_balance`, `shared_trait_call`, `drop_insertion`, `shared_trait_destroy`, `return_widening`, each marked `⟂`) — executed in **declared row order** by `axle_sema_kernel::pass::Pipeline`. Each row's `requires` labels encode the ordering invariants; `Pipeline::try_new` (the sole constructor) verifies the declared order satisfies them in every build profile and never re-sorts, so the intermediate HIR downstream checks observe stays stable. The label *is* the pass id — there is no parallel enum to keep in sync — and a pinned-order unit test locks the exact chain.

The eleven interleaved transforms sit inside the check block by design — listed
here with `exception_check`, the one check whose position depends on one of
them:

- `window_proof` `requires: []`, then `window_contract` `requires: ["window_proof"]`: the first rows of the table. `window_proof` is a `Lower` row, not an optional one: it interprets every body that holds a store into a bounded slot the lowering could not prove (`RangeMode::Window`) and withdraws each one the intervals show to fit, reading no optional pass's output, so a program is accepted or refused alike at `-O0`, at `-O1`, under `axle check` and in the editor. `window_contract` is the `Verify` row that follows it and refuses every store left (E0820). Design: [`value-range.md`](../analyses/value-range.md#declared-windows--a-premise-and-its-proof).

- `rebound_shared_params` `requires: ["ownership"]`: moves a `Shared<T>` parameter the body stores into onto an entry binding of its own (`var s = s;`, every naming of `s` retargeted), so its stores and its last value are balanced by the rules a local's already are. **After** `ownership`, which judges the body as written; **before** `param_rc_convention`, which reads the binding's copy as a capture and keeps the parameter `Consumes`, and before `local_nullability`, which stamps the binding. Design: [`shared-refcount.md`](../../memory/tiers/shared-refcount.md#a-parameter-the-callee-stores-into).
- `param_rc_convention` `requires: ["ownership", "rebound_shared_params"]`: runs **after** `ownership::check` has settled the moves it reads (own vs borrow, escape shapes) and after the entry bindings exist, and **before** `refcount_balance`, stamping each `Shared<T>` parameter's refcount calling convention (`Consumes` default / proven `Borrows`) so the balancer can skip the co-ownership inc of a `Borrows` slot.
- `own_arg_temps` `requires: ["ownership"]`: binds an owned rvalue argument to a local, so the release machinery — which recognises every provenance of sole ownership in *initialiser* position, against a local — can reach a value that would otherwise never become one — including the `Shared<T>` handle under a method receiver's payload cast (`make().getVox(1)`), which is named so its count is given back, the call result a field is read from (`make().surface`, also inside the value stored into a place reached without acting, `+=` included), a struct value that owns storage, and a `Shared<T> | null` call result (`list.get(i)` as a statement), whose count is owed whether or not the slot was empty. Decides nothing about ownership itself: after `ownership`, whose move discipline the hoisted binding is then read under, and before `drop_insertion`, whose vocabulary it widens.
- `local_nullability` `requires: ["ownership"]`: stamps `HirLocal::nullability`, so a local bound from a zeroed `Shared<T>` slot stays `MaybeNull`. **Before** `refcount_balance` and `drop_insertion`, whose inc and dec of one binding must carry the same null guard.
- `refcount_balance` `requires: ["param_rc_convention", "local_nullability"]`: runs **after** the convention and nullability stamps and **before** `drop_insertion` (so it sees the balanced `RefcountInc` / `RefcountDec` pairs).
- `shared_trait_call` `requires: ["refcount_balance"]`: synthesizes one
  `__axle_trait_call$<Trait>$<method>` per dispatched non-applied pair and
  rewrites the call sites to it, so codegen emits the tag `switch` once instead
  of once per site. Runs before `drop_insertion` (whose call graph it changes)
  and before the analyses, which run after this phase. Skipped for the stdlib
  build, whose exported generic bodies are re-instantiated without the table.
- `drop_insertion` `requires: ["refcount_balance"]`: emits the per-scope cleanup at every exit edge, and releases the value an owned single-owner field store displaces, recorded in the same per-function table — refcounted slots left to `refcount_balance`, each displaced value and each final value released once. It is the one transform that also pushes errors.
- `shared_trait_destroy` `requires: ["drop_insertion"]`: synthesizes one
  `__axle_trait_destroy$<Trait>(object)` per released non-generic trait and
  rewrites its `DropTraitObject` sites to a call of it, so the teardown `switch`
  is emitted once per trait. A generic trait keeps the inline switch, its
  release being written over the instantiation. Skipped for the stdlib build for
  the same reason as `shared_trait_call`.
- Both shared-dispatch rows gate on `!flags.is_stdlib_module`; a compilation
  that skips them — the stdlib build, and any table-driven fixture — keeps the
  inline switch, which is why codegen's dispatchers are a fallback rather than
  the only lowering.
- `exception_check` `requires: ["drop_insertion"]`: runs **after** `drop_insertion`, so the freshly-inserted decrement / free / dtor statements are counted in throw / exception propagation — a synthesised dtor can itself throw, and its cleanup edges must be present before propagation is verified. The edge is mechanical (`Pipeline::try_new` rejects any reorder that violates it), not merely a comment on the authored order.
- `return_widening` `requires: ["return_type"]`: widens return expressions only once the return type has been validated.

One further `requires` edge orders the diagnostics without a hard data dependency: `async_check requires: ["double_await", "drop_insertion"]` (it groups the concurrency diagnostics and reads the cleanups `drop_insertion` synthesised).

`async_check` settles E0767 off the shared call edges rather than off a body's
text:

- **Seeds and closure.** `axle_hir_facts::call::suspending` seeds the plain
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

`main_present` is gated by `gate_main_present`: it executes only when `entry_point required && !is_stdlib_module`, so stdlib modules and LSP / partial-edit analysis skip it. The two shared-dispatch rows above gate on `!is_stdlib_module` for the same family of reasons.

`escape::promote_arena_allocations` is chained off `promote_stack_allocations` rather than exposed as a separate transform row / toggle — the two passes share one `OwnershipFacts` build and the collector results (via the shared `OriginMap`) and would re-walk the program redundantly if split.

## See also

- [`pre-passes.md`](pre-passes.md) — pre-pass detail (preregister + lower_declarations)
- [`config.md`](config.md) — `TransformsToggle` + `PipelineConfig` for LSP / opt-level
- [`../transforms/overview.md`](../transforms/overview.md) — pre/post split + pass list
- [`../checks/`](../checks/) — blocking walkers
- [`../analyses/`](../analyses/) — post-transform analyses
- [`../../overview/pipeline.md`](../../overview/pipeline.md) — sema's place in the whole pipeline
