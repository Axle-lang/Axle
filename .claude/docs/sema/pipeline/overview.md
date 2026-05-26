# Sema pipeline — 6-stage orchestration

`build_with_ctx` (in `hir_builder/mod.rs`) is the orchestrator. The order below is non-negotiable — every step's position is justified by an invariant a later step depends on. The source carries an inline comment at each transition documenting that rationale.

```
┌────────────────────────────────────────────────────────────┐
│ 0. Stdlib synthesis                                        │
│    synthesize_prelude / synthesize_imports                 │
├────────────────────────────────────────────────────────────┤
│ 1. Pre-passes (hir_builder/passes/)                        │
│    preregister_ids        — reserve TypeId / FunctionId    │
│    preregister_signatures — fn signatures, no bodies       │
│    lower_decls            — bodies → HIR                   │
│    ctx.naming.ids.freeze()                                 │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms (hir_passes::pipeline::run_pre_check)│
│    const_fold                                              │
│    → peephole + abs_idiom + array_idioms                   │
│    → escape::promote_stack_allocations                     │
│      (which chains escape::promote_arena_allocations)      │
├────────────────────────────────────────────────────────────┤
│ 3. Ownership checks + drop_insertion insertion                    │
│    ownership::check               — E0281 / E0501-E0508    │
│    hir_passes::refcount_balance   — RefcountInc on alias   │
│    hir_passes::drop_insertion            — emit per-scope drop_insertion │
│                                     (RefcountDec / Free /  │
│                                     FreeArray / StringFree │
│                                     / MutexDestroy /       │
│                                     StackDtor) at every    │
│                                     exit edge              │
│    exception_check::check         — E0005                  │
│    flow::check                    — E0001 / E0008 / E0013  │
│                                     / E0021                │
│    return_type::check             — E0001                  │
│    range_check::check                                      │
│    double_await::check            — E0510                  │
│    closeable_check::check         — E0511                  │
│    unsupported_features           — E0700/E0701/E0703/...  │
│    main_present::check            — conditional            │
├────────────────────────────────────────────────────────────┤
│ 4. Post-check transforms (run_post_check)                  │
│    inline_trivial → strength_reduce → dce                  │
│    → uninit_alloc → monotonic_break → slot_class           │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (hir_analyses/)                                │
│    may_throw · tail_call · purity · termination            │
│    arena_usage · loop_arena_scope · ctor_init · loop_shape │
│    main_signature · param_abi_attrs · inline_decision      │
│    ffi_string_ownership                                    │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants                                        │
│    program.assert_well_formed / validate_references        │
└────────────────────────────────────────────────────────────┘
```

## Why pre-check vs post-check

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` never exposed. Inlining must therefore **follow** the safety walkers, otherwise the walkers would analyse against shapes the user did not write. Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against — they never invent new ownership edges.

`refcount_balance` and `drop_insertion` are transforms but sit inside the check block by design :

- `refcount_balance` runs **after** `ownership::check` (so the walker observes the user-visible binding shape) and **before** `drop_insertion` (so the drop_insertion pass sees the balanced `RefcountInc` / `RefcountDec` pairs).
- `drop_insertion` runs **after** `refcount_balance` and **before** `exception_check` / `may_throw`, so the freshly-inserted decrement / free / dtor statements are counted in throw / exception propagation.

`escape::promote_arena_allocations` is chained off `promote_stack_allocations` rather than exposed as a separate `pipeline.rs` toggle — the two passes share the collector results (via the shared `OriginMap`) and would re-walk the program redundantly if split.

## See also

- [`pre-passes.md`](pre-passes.md) — 3 pre-passes detail
- [`config.md`](config.md) — `TransformsToggle` + `PipelineConfig` for LSP / opt-level
- [`../transforms/overview.md`](../transforms/overview.md) — pre/post split + pass list
- [`../checks/`](../checks/) — blocking walkers
- [`../analyses/`](../analyses/) — post-transform analyses
