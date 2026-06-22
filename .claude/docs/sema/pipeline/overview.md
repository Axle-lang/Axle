# Sema pipeline — staged orchestration

`SemaPipeline` (in `hir_builder/pipeline/orchestrate.rs`) is the orchestrator; `build_with_ctx` (in `hir_builder/mod.rs`) is a one-line delegator to `SemaPipeline::new(ast, ctx, profiler).run()`. `run()` drives one method per phase behind two `errors.is_empty()` gates: the first guards the optimise/escape half (it runs only when lowering left no errors), the second guards async lowering + the post-check transforms + analyses + debug invariant asserts (they run only when the blocking checks then left no errors, so no phase ever runs on a HIR a check has already rejected). The order below is non-negotiable — every step's position is justified by an invariant a later step depends on. Each phase method carries a doc comment documenting that rationale.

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
│    check_inheritance        — E0001 extends-Exception +    │
│                               E0032 cycle, order-independent│
│    (record_exports          — workspace only)              │
│    lower_declarations       — bodies → HIR                 │
│    freeze():                                               │
│      ctx.naming.ids.freeze()                               │
│      publish next_node_id high-water mark onto program     │
│    synth_dtor::run          — synthesised field-freeing    │
│                               destructors (fresh ids, post-│
│                               freeze, before any check)    │
│    (stamp_crate_symbols     — workspace only: link_name;   │
│                               runs after synth_dtor so a   │
│                               dependency-crate dtor is     │
│                               crate-mangled too)           │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms (hir_passes::pipeline::run_pre_check)│
│    const_fold                                              │
│    → peephole + abs_idiom + array_idioms                   │
│    → escape::promote_stack_allocations                     │
│      (which chains escape::promote_arena_allocations)      │
│    Plus, run directly by orchestrate::run before checks:   │
│    returns_owned_string::compute  (string-return ownership)│
│    materialize_temps::run         (hoist owned-str temps)  │
├────────────────────────────────────────────────────────────┤
│ 3. Blocking checks + interleaved transforms                │
│    (CheckRegistry, hir_builder/pipeline/checks_run.rs —    │
│     15 HirCheck adapters run in declared array order)      │
│    ownership::check         — E0281/E0501/E0504/E0505/     │
│                               E0506/E0508/E0513             │
│    ⟂ refcount_balance::run  — RefcountInc on alias         │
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
│    return_type::check       — E0001                        │
│    ⟂ return_widening::run   — widen return exprs           │
│    range_check::check       — E0517 / E0518               │
│    double_await::check      — E0510                        │
│    async_check::check       — E0721-E0726 / E0729          │
│    closeable_check::check   — E0511 / E0014                │
│    abstract_methods::check  — E0023 / E0024 / E0025        │
│    interface_conformance::check — E0026 / E0029            │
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
│    inline_trivial → self_tail_call → strength_reduce       │
│    → licm → cse → dce → uninit_alloc → monotonic_break     │
│    → auto_vectorize → slot_class                           │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (hir_analyses::run_all), in this order         │
│    may_throw · tail_call · call_effects · purity           │
│    termination · cold_fn · arena_usage · ctor_init         │
│    zero_init · loop_shape · alloc_routing · loop_arena_scope│
│    loop_unroll · index_signedness · main_signature         │
│    tail_expr · param_abi_attrs · load_abi_attrs            │
│    inline_decision · subclass_closure · interface_vtables  │
│    template_body                                           │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants (assert_invariants, debug builds only) │
│    program.assert_well_formed / assert_analyses_ran        │
│    / validate_references                                   │
└────────────────────────────────────────────────────────────┘
```

Several diagnostics are raised during AST→HIR lowering rather than by a blocking-check pass, so they do not appear in the stage-3 list above: bounds analysis stamps E0293 / E0294 while lowering an index; `new T()` on an abstract class raises E0022; an interface call to a method outside the contract raises E0030; the two-worlds verb mismatch raises E0719 / E0728 during call dispatch; and a raw-pointer op outside `unsafe` raises E0707 in the lowering of `Deref` / `Cast`.

Two read-only analyses run **outside** `hir_analyses::run_all`, earlier in
`orchestrate::run`, because their matcher needs a pre-rewrite HIR shape:
`returns_owned_string::compute` (before `materialize_temps` hoists owned-string
calls) and `ffi_string_ownership::compute` (before async lowering rewrites
`let x = <native call>` into a frame-field store). Both still flip their
`analyses_run` bit so `assert_analyses_ran` holds.

## Why pre-check vs post-check

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` never exposed. Inlining must therefore **follow** the safety walkers, otherwise the walkers would analyse against shapes the user did not write. Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against — they never invent new ownership edges.

Async lowering sits **between** the blocking checks and the post-check transforms: the checks must see the natural bodies (drop-insertion's cleanups then travel through the frame rewrite), and `slot_class` (in post-check) must annotate the final coroutine machine shape. It is skipped when a blocking check errored, and on the LSP path (hover wants source-shaped HIR; the LSP never codegens).

## The CheckRegistry

The blocking sequence is declared as data in `CheckRegistry` (`hir_builder/pipeline/checks_run.rs`): fifteen `HirCheck` adapters — twelve read-only checks plus three interleaved mutating transforms (`refcount_balance`, `drop_insertion`, `return_widening`, each marked `⟂`) — executed in **declared array order**. Each adapter's `requires()` edges encode the ordering invariants, and a debug-only `assert_topological` verifies the declared order is a valid linearisation of those edges (it never re-sorts, so the intermediate HIR downstream checks observe stays stable). The `CheckId` enum names every step.

The three interleaved transforms sit inside the check block by design :

- `refcount_balance` `requires(Ownership)`: runs **after** `ownership::check` (so the walker observes the user-visible binding shape) and **before** `drop_insertion` (so drop_insertion sees the balanced `RefcountInc` / `RefcountDec` pairs).
- `drop_insertion` `requires(RefcountBalance)`: runs **after** `refcount_balance` and **before** `exception_check`, so the freshly-inserted decrement / free / dtor statements are counted in throw / exception propagation. It is the one transform that also pushes errors.
- `return_widening` `requires(ReturnType)`: widens return expressions only once the return type has been validated.

Two further `requires` edges order the diagnostics without a hard data dependency: `async_check requires(DoubleAwait)` (groups the concurrency diagnostics) and `interface_conformance requires(AbstractMethods)` (an abstract class is exempt from conformance — its override obligation is diagnosed by the abstract-contract pass first).

`main_present` carries a `should_run` gate: it executes only when `require_main && !is_stdlib_module`, so stdlib modules and LSP / partial-edit analysis skip it.

`escape::promote_arena_allocations` is chained off `promote_stack_allocations` rather than exposed as a separate `pipeline.rs` toggle — the two passes share the collector results (via the shared `OriginMap`) and would re-walk the program redundantly if split.

## See also

- [`pre-passes.md`](pre-passes.md) — pre-pass detail (preregister + lower_declarations)
- [`config.md`](config.md) — `TransformsToggle` + `PipelineConfig` for LSP / opt-level
- [`../transforms/overview.md`](../transforms/overview.md) — pre/post split + pass list
- [`../checks/`](../checks/) — blocking walkers
- [`../analyses/`](../analyses/) — post-transform analyses
- [`../../overview/pipeline.md`](../../overview/pipeline.md) — sema's place in the whole pipeline
