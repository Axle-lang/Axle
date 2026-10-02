# Type resolution

How `AxleType` (AST) becomes `HirType`. Lookup table + scope env + caching.

## `IdTable`

`hir_builder/tables/` — maps `name → TypeId` (and `name → FunctionId`). Populated during `preregister_ids`, **frozen** after `lower_declarations`.

Every typed setter asserts `assert_unfrozen` to prevent transforms from minting ids unknown to codegen.

## `ScopeEnv`

`hir_builder/scope.rs` — stack of scope frames. Each entry maps
`name → Symbol`, where `Symbol.kind` is a `SymbolKind` of `Local(LocalId)`
or `Param(ParamId)` (the symbol also carries its `HirType` and
`Mutability`). Functions and types are not held in the scope env — they
resolve through the `IdTable` / naming cache. Push on block entry, pop on
exit.

## `Named { "X" }` resolution path

```
  Named { "X" }
      │
      ▼
  ScopeEnv (locals, params) ──found──▶ Symbol.kind (Local/Param)
      │ not found
      ▼
  IdTable (top-level types / fns) ──found──▶ TypeId / FunctionId
      │ not found
      ▼
  builtin classes (stdlib-class-synthesis.md) ──found──▶ synthesised TypeId
      │ not found
      ▼
  is_stdlib_context? ──yes──▶ HirType::Unit  (template bitcode still emits)
      │ no
      ▼
  E0014
```

## Method-call dispatch & overload resolution

`hir_builder/expr/dispatch/calls/method.rs` and `calls/args/resolution.rs` — lowers
`obj.method(args)` (instance) and `ClassName::method(args)` (static-style)
into a `HirExprKind::Call` carrying the `HirCallTarget` codegen dispatches
on.

Both call shapes converge on one shared tail, `finish_method_call`; their
only difference is where the receiver value comes from, modelled by
`enum ReceiverSource`:

- `Value(HirExpr)` — the converted `obj` receiver (instance call).
- `SynthAlloc(TypeId)` — the `ClassName::method()` desugar; a
  `new ClassName()` allocation is synthesised as the receiver, but only
  once the resolved method turns out to be an instance method.

`finish_method_call` then, uniformly for both shapes, prepends the
receiver as `self` for an instance method (dropping it for a static one),
applies the receiver instantiation's generic substitution
(`stdlib_class::method_substitution`) to the return type and the checked
signature, and builds `HirCallTarget::Method { class, method }`. A static
method receives **no** synthetic `self` receiver: the user args pass through
verbatim (CONV-012) — prepending a receiver would hand the LLVM signature
one argument too many.

### Overload scoring

`resolve_overload` walks the receiver class's inheritance chain
(`base_chain`, most-derived first) and, within each class, picks the
tightest-scoring overload of `method` whose user-visible parameters accept
the argument types. The score is a two-level `ArgMatch`: `Exact` (every
argument matches by identity or subclass) ranks over `Widened` (at least
one argument matched only through a numeric widening the call-argument
assignability rule accepts — `i32 → i64`, `i32 → f64`, …). An exact
overload therefore always beats a widened one of the same name; numeric
widening is integrated into resolution rather than bolted on afterwards.
Score ties keep the first entry (declaration order); a most-derived class
that declares any accepting overload shadows an inherited one. When no
overload accepts the args the caller falls back to the name-only
`resolve_method` for a "method not found" diagnostic.

```
  resolve_overload(class, method, user_args)
        │
        ▼
  base_chain(class)  — most-derived first, cycle-bounded
        │
  for each class C in the chain:
        │
        ▼
  method_overloads(C, method)  — every overload C declares under that name
        │
        ▼
  score each via method_match_score(user_args)
        ├─ every param Exact (identity/subclass)    ──▶ ArgMatch::Exact
        ├─ ≥1 param needs numeric widening           ──▶ ArgMatch::Widened
        └─ any param incompatible even widened        ──▶ None (drop candidate)
        │
        ▼
  any candidate scored? ──yes──▶ min_by_key(score)        (Exact < Widened;
        │                        first entry wins a tie —  declaration order)
        │                        STOP — this class shadows a base's overload
        │ no candidate in C
        ▼
  next class in base_chain (repeat)
        │
        ▼
  chain exhausted, nothing scored ──▶ resolve_method (name-only fallback,
                                        "method not found" diagnostic)
```

## Memoization

`hir_builder/types/` is a stateless resolver — `resolve(ctx, ty)` walks
each `AxleType` to its `HirType` with no per-type cache. The one
memoization is `GenericsCtx::instances`, a
`HashMap<(TypeId, InstantiationKey), TypeId>` keyed on the template id and the
concrete type-argument identity, that collapses repeated
generic instantiations (`ArrayList<i32>` referenced twice resolves to a
single instantiated `TypeId`) — see
[`stdlib-class-synthesis.md`](stdlib-class-synthesis.md). It survives the
whole sema run; it is not scope-scoped.

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — builtin class resolution
- [`../typing/assignability.md`](../typing/assignability.md) — promotion / coercion
- [`lower-ctx.md`](lower-ctx.md) — LowerCtx hosts IdTable + ScopeEnv
