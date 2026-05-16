# State carriers — `ProgramCodegen` / `ModuleCg` / `EmitState` / `EmitFnCtx`

Three nested carriers so per-function work doesn't fight the borrow checker against module-level data.

## `ModuleCg<'ctx>`

Module-level. Cleared once per `compile`.
- `context`, `module`, `builder`
- `type_mapper: HirTypeMapper`
- `functions: Vec<FunctionValue>`
- `class_tables`
- `string_globals: HashMap<StringId, GlobalValue>`
- `functions_frozen: bool`

## `EmitState<'ctx>`

Per-function. Reset on each `emit_body`. 321 lines total.

### Long-lived (survives the whole fn)
- `current_class`, `current_this`, `current_locals`, `current_params`
- `entry_block`, `function_uses_arena`
- `local_slot_classes`

### Stacks (push/pop around blocks)
- `loop_stack`, `defer_stack`, `cleanup_stack`, `try_catch_stack`

### Block-scoped caches (cleared on position_at_end)
- `local_load_cache`, `heap_ptr_cache`, `heap_ptr_cache_fn`
- `gep_cache`, `gep_value_cache`, `arith_cache`
- `load_cache_block` — current-BB marker for invalidation

Planned split into `EmitStateLong` + `EmitStateScoped` (with snapshot/restore API) — see [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §10.3.

## `ProgramCodegen<'ctx, 'hir>`

Owns `ModuleCg`, the borrowed `&HirProgram`, the active `EmitState`, and the `StdlibMetadata` for resolving internal roles via `AbiResolver`.

## `EmitFnCtx<'ctx, 'p>`

Transient view used by helpers that need a fixed slice of state without borrowing the whole codegen. Common pattern when calling sub-builders from inside a `Builder` borrow.

## Block-scoped cache invalidation

The `local_load_cache` (and other scoped caches) must be cleared on each `position_at_end(new_bb)`. Otherwise cached reads would survive across a BB boundary that makes them invalid.

The `load_cache_block` field tracks the current BB; the `position_at_end` helper clears if different.

## See also

- [`overview.md`](overview.md) — when each carrier is used
- [`dispatch.md`](dispatch.md) — dispatchers mutating EmitState
