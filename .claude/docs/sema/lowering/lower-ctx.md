# `LowerCtx` — sema state design

`LowerCtx` (in `hir_builder/ctx/lower_ctx.rs`) carries the shared state during the AST → HIR walk. Three logical levels: per-program, per-function, per-expression.

## Levels

### Per-program
Survives the whole sema run.
- `program: HirProgram` (under construction)
- `naming: NamingCache` (ids + signatures, frozen after pre-passes)
- `errors: Vec<SemanticError>`
- `stdlib_meta: StdlibMetadata` (empty `default()` by construction; populated by `with_stdlib_metadata()`)
- `is_stdlib_module: bool`
- `simd_capabilities: Option<SimdCapabilities>`

### Per-function
Push/pop around each `convert_function`.
- `current_class: Option<TypeId>`
- `current_self_param: Option<ParamId>`
- `current_locals: Vec<HirLocal>`
- `scope: ScopeEnv`
- `bounds_scope: BoundsScope`
- `null_scope: NullScope`
- Counters `next_local_id`, `next_param_id`

### Per-expression
Push/pop per visited expression.
- `next_hir_node_id: NodeId`

## RAII guards

Per-function and per-expression transitions are guarded by RAII structs. Drop performs the pop, ensuring auto-clean even on early return / panic.

```rust
let _guard = LowerFnCtx::new(&mut ctx);
// ... walk body ...
// _guard drop here → saved state restored
```

## Open work — splitting

`LowerCtx` has ~14 public fields today — mixing levels. A planned split into 3 separate structs (`ProgramCtx`, `FunctionCtx<'p>`, `ExprCtx<'f>`) with a strict borrow hierarchy. See [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §10.3.

## See also

- [`../pipeline/pre-passes.md`](../pipeline/pre-passes.md) — when LowerCtx is created
- [`type-resolution.md`](type-resolution.md) — how LowerCtx resolves types
- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — null_scope usage
