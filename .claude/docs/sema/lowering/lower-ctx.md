# `LowerCtx` — sema state design

`LowerCtx` (in `hir_builder/ctx/lower_ctx.rs`) carries the shared
state during the AST → HIR walk. Both the type and its fields are
`pub(crate)` — sema's external surface is `analyze_with_opts` /
`AnalyzeOptions`, never the lowering context.

The state is partitioned along a per-program / per-function axis.
The per-function half lives on a dedicated [`FunctionCtx`] reached as
`ctx.fn_ctx`, which makes nested-function lowering a one-line
snapshot/restore via `mem::take`.

## Per-program state (on `LowerCtx` directly)

Survives the whole sema run.

| Field | Role |
|---|---|
| `program: HirProgram` | the HIR being built |
| `errors: Vec<SemanticError>` | accumulated diagnostics |
| `naming: NamingCache` | grouped ids + signatures; `naming.ids.freeze()` runs after the body-lowering pass (which may still register nested-function names) and before the blocking checks / analyses |
| `stdlib_meta: StdlibMetadata` | empty by `new()`; populated via `with_stdlib_metadata(meta)` (production) or injected by tests |
| `is_stdlib_module: bool` | relaxations for stdlib `.axle` source |
| `inline_trivial: bool` | gate for the post-check `inline_trivial` transform |
| `require_main: bool` | gate for `E0001` (main-present check) — CLI on, LSP off |
| `simd_capabilities: Option<SimdCapabilities>` | host SIMD features for `@vectorize` validation |
| `next_hir_node_id: u32` | monotonic `HirNodeId` allocator |
| `type_param_scope: Vec<String>` | currently-visible generic type params; push/pop balanced via `with_type_param_scope` |
| `generic_instances: HashMap<(TypeId, Vec<&'static str>), TypeId>` | memoization of generic instantiations |
| `instantiate_depth: u32` | recursion guard for `try_instantiate` |

## Per-function state (`fn_ctx: FunctionCtx`)

`FunctionCtx` lives in `hir_builder/ctx/function_ctx.rs`. Reset by
`begin_function` at the start of every function body.

| Field | Role |
|---|---|
| `scope: ScopeEnv` | lexical scope for name resolution |
| `current_locals: Vec<HirLocal>` | locals introduced by the function being converted; drained into the resulting `HirFunction` at the end of assembly |
| `current_class: Option<TypeId>` | `Some(_)` while lowering a method/ctor/dtor body |
| `current_self_param: Option<ParamId>` | `ParamId` of the implicit `self` |
| `current_ctor_class: Option<TypeId>` | `Some(_)` only while lowering a **constructor** body; lets `lvalue::convert` permit `readonly`-field writes on `this` in the ctor and reject them everywhere else |
| `bounds_scope: BoundsScope` | compile-time integer-range table |
| `null_scope: NullScope` | null-narrowing table |
| `next_local_id: u32` | per-function `LocalId` counter |
| `next_param_id: u32` | per-function `ParamId` counter |
| `unsafe_depth: u32` | lexical nesting depth of `unsafe { … }` blocks; `> 0` permits raw-pointer ops (deref of `ptr<T>`, `i64 ↔ ptr` casts), else they are rejected with **E0707**. Per-function so a nested `fn` does not inherit the marker |

## Nested-function lowering: snapshot / restore

When the lowering walker enters a nested function, the entire per-fn
state needs to be saved and restored on exit. Enumerating the fields by
hand is an error-prone source of leaks (a forgotten `bounds_scope` /
`null_scope` would bleed into the parent), so the snapshot is an atomic
en-bloc swap:

```rust
// hir_builder/ctx/function_ctx.rs
impl FunctionCtx {
    pub fn snapshot(&mut self) -> FunctionCtx { std::mem::take(self) }
    pub fn restore(&mut self, snap: FunctionCtx) { *self = snap; }
}
```

Any new per-fn field added to `FunctionCtx` is captured by the swap
without touching the snapshot site — the bug class is closed
structurally.

## Scope helpers

- `with_type_param_scope(params, f)` — push generic params, run `f`,
  pop. Outer params stay visible from inside (stack semantics).
- `with_scope(f)` — push `scope` + `bounds_scope` + `null_scope`,
  run `f`, pop all three in reverse order. The single push/pop point for
  every nested-scope lowering site (block, if, while, for-loop,
  try-resources, lambda, match-arm, catch).
- `with_unsafe(f)` — raise `unsafe_depth` around `f`, restore on exit.
  Wrapped around an `unsafe { … }` block's body lowering so the
  raw-pointer gates (`in_unsafe()`) accept `ptr<T>` deref / `i64 ↔ ptr`
  casts inside it.

## See also

- [`../pipeline/pre-passes.md`](../pipeline/pre-passes.md) — when LowerCtx is created
- [`type-resolution.md`](type-resolution.md) — how LowerCtx resolves types
- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — `null_scope` usage
