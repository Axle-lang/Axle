# Sema pipeline — 6-stage orchestration

`SemaPipeline` (in `hir_builder/pipeline/orchestrate.rs`) is the orchestrator; `build_with_ctx` (in `hir_builder/mod.rs`) is a one-line delegator to `SemaPipeline::new(ast, ctx).run()`. `run()` drives one method per phase behind two `errors.is_empty()` gates: the first guards the optimise/escape half (it runs only when lowering left no errors), the second guards the post-check transforms / analyses / debug invariant asserts (they run only when the blocking checks then left no errors, so no phase ever runs on a HIR a check has already rejected). The order below is non-negotiable — every step's position is justified by an invariant a later step depends on. Each phase method carries a doc comment documenting that rationale.

```
┌────────────────────────────────────────────────────────────┐
│ 0. Stdlib synthesis                                        │
│    synthesize_prelude / synthesize_imports /               │
│    synthesize_user_class_bases                             │
├────────────────────────────────────────────────────────────┤
│ 1. Pre-passes (hir_builder/passes/)                        │
│    preregister_ids          — reserve TypeId / FunctionId  │
│    preregister_signatures   — fn signatures, no bodies     │
│    preregister_field_layouts— flattened base-first field   │
│                               layout per user class        │
│    lower_declarations       — bodies → HIR                 │
│    ctx.naming.ids.freeze()  — also publishes next_node_id  │
│    synth_dtor::run          — synthesised field-freeing    │
│                               destructors (fresh ids, post-│
│                               freeze, before any check)    │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms (hir_passes::pipeline::run_pre_check)│
│    const_fold                                              │
│    → peephole + abs_idiom + array_idioms                   │
│    → escape::promote_stack_allocations                     │
│      (which chains escape::promote_arena_allocations)      │
├────────────────────────────────────────────────────────────┤
│ 3. Blocking checks + interleaved transforms                │
│    (CheckRegistry, hir_builder/pipeline/checks_run.rs —    │
│     12 HirCheck adapters run in declared array order)      │
│    ownership::check               — E0281 / E0501-E0508    │
│    ⟂ refcount_balance::run        — RefcountInc on alias   │
│    ⟂ drop_insertion::run          — emit per-scope cleanup │
│                                     (RefcountDec / Free /  │
│                                     FreeArray / DropArray /│
│                                     StringFree /           │
│                                     MutexDestroy /         │
│                                     StackDtor /            │
│                                     DropOwnedObject /      │
│                                     WeakDec) at every      │
│                                     exit edge              │
│    exception_check::check         — E0005                  │
│    flow::check                    — E0001 / E0008 / E0009  │
│                                     / E0013                │
│    return_type::check             — E0001                  │
│    ⟂ return_widening::run         — widen return exprs     │
│    range_check::check                                      │
│    double_await::check            — E0510                  │
│    closeable_check::check         — E0511                  │
│    unsupported_features::check    — E0700/E0701/E0703/...  │
│    main_present::check            — conditional            │
├────────────────────────────────────────────────────────────┤
│ 4. Post-check transforms (run_post_check)                  │
│    inline_trivial → self_tail_call → strength_reduce       │
│    → licm → cse → dce → uninit_alloc → monotonic_break     │
│    → auto_vectorize → slot_class                           │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (hir_analyses/run_all)                         │
│    may_throw · tail_call · call_effects · purity           │
│    termination · arena_usage · ffi_string_ownership        │
│    ctor_init · loop_shape · alloc_routing · loop_arena_scope│
│    loop_unroll · index_signedness · main_signature         │
│    param_abi_attrs · load_abi_attrs · inline_decision      │
│    subclass_closure                                        │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants                                        │
│    program.assert_well_formed / assert_analyses_ran        │
│    / validate_references                                   │
└────────────────────────────────────────────────────────────┘
```

## Why pre-check vs post-check

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` never exposed. Inlining must therefore **follow** the safety walkers, otherwise the walkers would analyse against shapes the user did not write. Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against — they never invent new ownership edges.

The blocking sequence is declared as data in `CheckRegistry` (`hir_builder/pipeline/checks_run.rs`): twelve `HirCheck` adapters — nine read-only checks plus three interleaved mutating transforms (`refcount_balance`, `drop_insertion`, `return_widening`, each marked `⟂`) — executed in **declared array order**. Each adapter's `requires()` edges encode the ordering invariants, and a debug-only `assert_topological` verifies the declared order is a valid linearisation of those edges (it never re-sorts, so the intermediate HIR downstream checks observe stays stable).

`refcount_balance`, `drop_insertion`, and `return_widening` are transforms but sit inside the check block by design :

- `refcount_balance` runs **after** `ownership::check` (so the walker observes the user-visible binding shape) and **before** `drop_insertion` (so the drop_insertion pass sees the balanced `RefcountInc` / `RefcountDec` pairs).
- `drop_insertion` runs **after** `refcount_balance` and **before** `exception_check` / `may_throw`, so the freshly-inserted decrement / free / dtor statements are counted in throw / exception propagation.
- `return_widening` runs **after** `return_type::check`, widening return expressions only once the return type has been validated.

`escape::promote_arena_allocations` is chained off `promote_stack_allocations` rather than exposed as a separate `pipeline.rs` toggle — the two passes share the collector results (via the shared `OriginMap`) and would re-walk the program redundantly if split.

## See also

- [`pre-passes.md`](pre-passes.md) — 3 pre-passes detail
- [`config.md`](config.md) — `TransformsToggle` + `PipelineConfig` for LSP / opt-level
- [`../transforms/overview.md`](../transforms/overview.md) — pre/post split + pass list
- [`../checks/`](../checks/) — blocking walkers
- [`../analyses/`](../analyses/) — post-transform analyses
