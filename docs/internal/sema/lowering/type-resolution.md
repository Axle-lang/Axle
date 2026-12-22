# Type resolution

How an `AxleType` (the type as the author wrote it, in the AST) becomes a
`HirType` (the resolved type every later pass reads). The work is a lookup
chain: a scope environment for locals, an id table for top-level names, and
a synthesis step for stdlib classes. The resolver itself keeps no per-type
cache; the only memo is the generic-instantiation table.

## `IdTable`

`hir_builder/tables/names.rs` — maps `name → TypeId` (and `name → FunctionId`).
Populated during `preregister_ids` and frozen (`IdTable::freeze`) before the
blocking checks and analyses run.

Every typed inserter asserts the table is still unfrozen, so a transform
cannot mint an id that codegen has never seen.

## `ScopeEnv`

`hir_builder/scope.rs` — a stack of scope frames. Each entry maps
`name → Symbol`, where `Symbol.kind` is a `SymbolKind` of `Local(LocalId)`
or `Param(ParamId)`. The symbol also carries its `HirType` and its
`Mutability`. Functions and types are not held in the scope env; they
resolve through the `IdTable` and the naming cache. Frames are pushed on
block entry and popped on exit; the root frame is never popped.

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
  builtin / stdlib classes (stdlib-class-synthesis.md) ──found──▶ synthesised TypeId
      │ not found
      ▼
  E0014 + HirType::Error
      (one exception: a stdlib exception root under
       UnknownExceptionPolicy::Degrade resolves to HirType::Unit)
```

An unresolved name is never a silent `Unit`. The `Unit` exception is
deliberately narrow: a stdlib source may name a throwable root that lives in
a sibling module it cannot see, and only that name is allowed through (see
[`lower-ctx.md`](lower-ctx.md#one-dispensation-three-readers--may_drop_unresolved_name)).

## Method-call dispatch & overload resolution

`hir_builder/expr/dispatch/calls/method.rs` (instance) and
`calls/method/static_call.rs` (`ClassName::method(args)`, static-style), with
overload choice in `calls/args/resolution.rs`. Both lower into a
`HirExprKind::Call` carrying the `HirCallTarget` codegen dispatches on.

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
`Exact` compares **nullability** before the class chain: `peel_class_id`
strips a `Nullable`, so `C | null` against a `C` parameter would otherwise
score exact and let declaration order decide between two overloads that differ
only there. A value that may be null never reaches a non-nullable parameter
exactly; a non-null value reaches a nullable one through the source-widening
rule, at `Widened`.
Score ties keep the first entry (declaration order); a most-derived class
that declares any accepting overload shadows an inherited one. When no
overload accepts the args the caller falls back to the name-only
`resolve_method` for a "method not found" diagnostic. A **constructor** call
resolves by arity then assignability and *refuses* a tie (E0774), so the two
call shapes state their tie policy deliberately rather than by accident.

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

`hir_builder/types/` is a stateless resolver — `resolve_type(ctx, ty)` walks
each `AxleType` to its `HirType` with no per-type cache. The one
memoization is `GenericsCtx::instances`, a
`HashMap<(TypeId, InstantiationKey), TypeId>` keyed on the template id and the
concrete type-argument identity, that collapses repeated
generic instantiations (`ArrayList<i32>` referenced twice resolves to a
single instantiated `TypeId`) — see
[`stdlib-class-synthesis.md`](stdlib-class-synthesis.md). It survives the
whole sema run; it is not scope-scoped.

A generic application written inside a generic class on that class's own
parameter (`Wrapper<T>` in `Box<T>`) resolves to an *abstract instance* through
the same cache; `GenericsCtx::abstract_uses` records, per class, which ones its
members named, and the class's instantiation rebinds them (same page).

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — builtin class resolution
- [`../typing/assignability.md`](../typing/assignability.md) — promotion / coercion
- [`lower-ctx.md`](lower-ctx.md) — LowerCtx hosts IdTable + ScopeEnv
- [`method-call-dispatch.md`](method-call-dispatch.md) — the order in which a method call picks its lowering.
