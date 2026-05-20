# Sema pipeline — 6-stage orchestration

`build_with_ctx` (in `hir_builder/mod.rs`) is the orchestrator. The order below is non-negotiable — see comments at each step in the source for rationale.

```
┌────────────────────────────────────────────────────────────┐
│ 0. Stdlib synthesis                                        │
│    synthesize_prelude / synthesize_imports                 │
├────────────────────────────────────────────────────────────┤
│ 1. Pre-passes (passes/)                                    │
│    preregister_ids        — reserve TypeId/FunctionId      │
│    preregister_signatures — fn signatures, no bodies       │
│    lower_declarations     — bodies → HIR                   │
│    ctx.naming.ids.freeze()                                 │
├────────────────────────────────────────────────────────────┤
│ 2. Pre-check transforms (transforms::pipeline::run_pre_check)│
│    const_fold → peephole + abs_idiom + array_idioms        │
│    → escape::promote_stack_allocations                     │
├────────────────────────────────────────────────────────────┤
│ 3. Blocking checks (checks/)                               │
│    ownership · exception · flow · return_type              │
│    range_check · double_await · unsupported_features       │
├────────────────────────────────────────────────────────────┤
│ 4. Post-check transforms (run_post_check)                  │
│    inline_trivial → strength_reduce → dce                  │
│    → uninit_alloc → monotonic_break → slot_class           │
├────────────────────────────────────────────────────────────┤
│ 5. Analyses (analysis/)                                    │
│    may_throw · tail_call · purity · termination            │
│    arena_usage · ctor_init · loop_shape · main_signature   │
│    param_abi_attrs · inline_decision                       │
├────────────────────────────────────────────────────────────┤
│ 6. Debug invariants                                        │
│    program.assert_well_formed / validate_references        │
└────────────────────────────────────────────────────────────┘
```

## Why pre-check vs post-check

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` didn't expose. Inlining must therefore **follow** the safety walkers. Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against.

## See also

- [`pre-passes.md`](pre-passes.md) — 3 pre-passes detail
- [`config.md`](config.md) — TransformsToggle + PipelineConfig for LSP/opt-level
- [`../transforms/overview.md`](../transforms/overview.md) — pre/post split + pass list
- [`../checks/`](../checks/) — 5 blocking walkers
- [`../analyses/`](../analyses/) — post-transform analyses
