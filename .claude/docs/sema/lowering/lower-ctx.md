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
| `is_stdlib_module: bool` | relaxations for stdlib `.axle` source. Not the predicate for the *isolation* ones — see below |
| `module_path: Option<String>` | the module this source declares its types under; stamped onto each into `HirProgram::type_modules` so a name written into LLVM metadata survives the stdlib's per-module bitcode merge |
| `inline_trivial: bool` | gate for the post-check `inline_trivial` transform |
| `require_main: bool` | gate for `E0001` (main-present check) — CLI on, LSP off |
| `simd_capabilities: Option<SimdCapabilities>` | host SIMD features for `@vectorize` validation |
| `node_ids: NodeIdAllocator` | the `HirNodeId` minter, exposed through the `axle_hir::NodeBuilder` impl — the same allocator type the post-lowering passes use, so both halves of sema share one fresh-id mechanism |
| `type_param_scope: Vec<String>` | the generic type params in scope at this point in the walk; push/pop balanced via `with_type_param_scope` |
| `generic_instances: HashMap<(TypeId, String), TypeId>` | memoization of generic class instantiations, keyed `(template, concrete-arg identity)` |
| `free_fn_instances: HashMap<(FunctionId, String), FunctionId>` | generic free-function monomorphisation cache |
| `class_param_bounds` / `trait_impl_self` | resolved bounds per generic-class param (E0601) / exact types a trait's `impl Self` table covers |
| `instantiate_depth: u32` | recursion guard for `try_instantiate` |
| `current_crate` / `dep_aliases` / `exports` | workspace state — the crate being lowered, its `use <alias>` → `CrateId` map, and the whole-workspace `pub`-export index; inert on the single-crate path |

### One dispensation, three readers — `may_drop_unresolved_name`

Each stdlib `.axle` file is analysed on its own, so a name declared by a
sibling module does not resolve. Three sites would otherwise report it, and
each drops it in silence instead: an unresolved throwable
(`unknown_exception_policy` → `Degrade`), an unresolved class base
(`type_def::class_inherit::resolve_inherited_type`), an unresolved trait
supertype (`type_def::trait_def::resolve_trait_supertype`).

The predicate for all three is `LowerCtx::may_drop_unresolved_name`, and it is
**not** `is_stdlib_module`:

```rust
self.is_stdlib_module && self.stdlib_meta.modules.is_empty()
```

`is_stdlib_module` alone answers *"this source may name a sibling"*. The
question the silence needs answered yes is *"this compilation is blind to its
siblings"*, and the two differ exactly where the dispensation stops being
warranted: the stdlib's own build is handed the pre-discovery view of every
sibling module (`axle_stdlib/build.rs`), so its metadata is never empty, and a
name that still fails there is a name that is wrong. The empty-metadata case is
the runtime's own `.axle` sources, which name types the stdlib declares while
the stdlib is built on top of them.

What a silent drop costs, per reader, and why none of it is visible:

| reader | dropped name becomes | consequence |
|---|---|---|
| `unknown_exception_policy` | a type with no class id in an `!` set | `exception_check` has nothing to compare and skips it |
| `resolve_inherited_type` | a class with no parent | its layout is its own fields alone, so **every inherited slot index is off by the base's field count** — and codegen transcribes those into GEP offsets |
| `resolve_trait_supertype` | a trait with one fewer contract | every implementer is checked against the shorter one |

Held by `test_may_drop_unresolved_name_only_without_a_sibling_view`, plus one
reader-level guard per site — each shown red against `is_stdlib_module` alone.

## Per-function state (`fn_ctx: FunctionCtx`)

`FunctionCtx` lives in `hir_builder/ctx/function_ctx.rs`. Reset by
`begin_function` at the start of every function body.

| Field | Role |
|---|---|
| `scope: ScopeEnv` | lexical scope for name resolution |
| `current_locals: Vec<HirLocal>` | locals introduced by the function being converted; drained into the resulting `HirFunction` at the end of assembly |
| `current_class: Option<TypeId>` | `Some(_)` while lowering a method/ctor/dtor body |
| `current_self_param: Option<ParamId>` | `ParamId` of the implicit `self` |
| `current_ctor_class: Option<TypeId>` | `Some(_)` only while lowering a **constructor** body; lets `lvalue::convert` permit `readonly`-field writes on `self` in the ctor and reject them everywhere else |
| `current_value_self: Option<(ParamId, HirType)>` | by-value `Self` receiver while lowering a trait `impl Self` body for a primitive |
| `bounds_scope: BoundsScope` | compile-time integer-range table |
| `null_scope: NullScope` | null-narrowing table |
| `type_scope: TypeScope` | flow type-narrowing table (`is` checks) |
| `next_local_id: IdAllocator<LocalId>` | per-function `LocalId` minter (checked monotone bump) |
| `next_param_id: IdAllocator<ParamId>` | per-function `ParamId` minter |
| `current_return_type: Option<HirType>` | declared return type of the body being lowered |
| `unsafe_depth: u32` | lexical nesting depth of `unsafe { … }` blocks; `> 0` permits raw-pointer ops (deref of `ptr<T>`, `i64 ↔ ptr` casts), else they are rejected with **E0707**. Per-function so a nested `fn` does not inherit the marker |
| `expected_lambda_sig: Option<FunctionSig>` | expected signature for the next lambda expression lowered; `take()`n by `lambda::check` to type an untyped lambda parameter from context |
| `const_bool_locals: HashMap<LocalId, bool>` | compile-time `bool` value of each `const` boolean local; read by bool-`match` exhaustiveness (see [`match-lowering.md`](match-lowering.md)) |
| `rebound_names: HashSet<String>` | every name a whole-binding write in this body can reach — `a = …`, `a += …`, `a++`, `&a`. Read off the AST before the walk starts, because both readers decide at the **declaration**: the array slot shape (`var_decl::promote_array_size`) and whether the binding carries its initialiser's range (see [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) §"Tier 0"). Answered by name, so homonyms in sibling scopes share the answer — a false *yes* costs a promotion or a range, a false *no* is unsound |
| `lambda_depth: u32` | lexical nesting depth of lambda bodies; `> 0` at a lambda's `check` marks a nested capturing closure, rejected with **E0700** |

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

## Minting helpers

The boilerplate every lowering site repeats is absorbed by inherent
constructors on `LowerCtx`:

- `make_expr(span, ty, kind)` / `make_error(span, ty)` — mint a node id
  and build the expression (the error form is the placeholder for a
  lowering that failed — never a `TypeId::new(0)` sentinel).
- `make_call(span, ty, target, args, callee_span)` — the shortcut over
  `NodeBuilder::build_call`; the per-site `CallEffect` is stamped later
  by `hir_analyses::call_effects`.
- `push_local(id, name, ty, span)` — push `HirLocal::new(id, name, ty,
  span)` onto `fn_ctx.current_locals`; the analysis-phase fields keep
  their defaults until their passes stamp them. Sites needing a
  non-default field still build `HirLocal { field, ..HirLocal::new(…) }`.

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
