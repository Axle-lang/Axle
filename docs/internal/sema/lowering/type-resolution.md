# Type resolution

**What.** How an `AxleType` (as written) becomes a `HirType` (the resolved type every later pass reads).

**Why.** Names are resolved once, at lowering; nothing downstream looks a type name up again.

**How to read.** [The path](#named--x--resolution-path) of a written type, then the [two tables](#idtable),
[overload scoring](#overload-scoring) and [the one memo](#memoization).

## In the code

| Step | File (under `hir_builder/`) | Entry point |
|---|---|---|
| Full resolution (diagnostics) | `types/mod.rs` | `resolve_type` |
| The same, diagnostics swallowed (pre-pass 2) | `types/mod.rs` | `resolve_type_silent` |
| Structural walk, read-only | `types/resolve_ctx.rs` | `ResolveCtx::resolve` |
| Names a type mentions | `types/named_refs.rs` | `collect_named_refs` |
| Name tables | `tables/names.rs` | `IdTable` |
| Value scopes | `scope.rs` | `ScopeEnv` |

The stdlib synthesis and the generic instantiation sit under `stdlib_class/`. Resolution runs wherever a
declaration or an expression writes a type: pre-pass 2 (silent) and pass 3 (the canonical diagnostics).

## `Named { "X" }` resolution path

```
  resolve_type(ctx, AxleType)
    │
    │ 1. collect_named_refs ─▶ for a name no table holds: synthesise the stdlib
    │                          class / trait / value type from the metadata
    │ 2. `Name<args>` ───────▶ try_instantiate ─▶ instance TypeId
    │ 3. nested `Name<args>` (in `[]`, `| null`) ─▶ instantiated bottom-up
    │ 4. bounded-window constants settled
    ▼
  ResolveCtx::resolve ── Named ──▶ resolve_named
    │
    ├─ `Range<T>`, unshadowed ─────────────▶ HirType::Range
    ├─ `Future` / `Shared` / `Weak` (1 arg) ─▶ Future / HeapShared / HeapWeak
    ├─ generic parameter in scope ─────────▶ TypeParam(i)
    ├─ SIMD spelling (`u8x16`) ────────────▶ Vec
    ├─ IdTable + signature table ──────────▶ class (HeapOwned), struct, enum,
    │                                        trait (TraitObject with args)
    └─ none ───────────────────────────────▶ E0014 + HirType::Error
```

| Rule | Detail |
|---|---|
| `ScopeEnv` is not consulted | it binds **values** (locals, parameters), not types |
| A stdlib type outside the prelude | needs a `use` (E0002); it is synthesised anyway to avoid a cascade. The stdlib's own modules are exempt |
| A generic parameter shadows | a stdlib or user type of the same name is not synthesised for it (`type_param_index`: first match wins) |
| `Shared<Node>` holds `User(Node)` | the `HeapOwned` a class name carries is peeled, matching what `share new C` stamps |
| An unresolved name is never a silent `Unit` | one exception below |

**The `Unit` exception.** Under `UnknownExceptionPolicy::Degrade`, a name in `STDLIB_EXCEPTION_NAMES` becomes
`Unit`: the runtime's sources declare contracts against classes the stdlib declares, built on top of it. See
[`lower-ctx.md`](lower-ctx.md#one-dispensation-three-readers--may_drop_unresolved_name).

Other variants map structurally; `Inferred` reaching resolution is an error, and a parser `Error` type stays
`HirType::Error`. A `Vec` lane must be numeric.

## `IdTable`

`hir_builder/tables/names.rs`: `name → TypeId`, `name → FunctionId`, plus globals, import and module aliases.

| When | What |
|---|---|
| Populated | during `preregister_ids` (and nested-function names during body lowering) |
| Frozen | by `IdTable::freeze`, at the end of the AST → HIR lowering (`lowering/mod.rs`), before the blocking checks and analyses |
| Guard | every typed inserter asserts the table is unfrozen, so a transform cannot mint an id codegen never saw (tests `insert_type_after_freeze_panics` and siblings) |

## `ScopeEnv`

`hir_builder/scope.rs`: a stack of frames mapping `name → Symbol`.

| `Symbol` field | Content |
|---|---|
| `kind` | `SymbolKind::Local(LocalId)` or `Param(ParamId)` |
| `ty` | its `HirType` |
| `mutability` | `var` is mutable, `let` is not; a parameter only when `mut` and held by value |

Frames are pushed on block entry and popped on exit; the root frame is never popped. Functions and types are
not held here: they resolve through the `IdTable` and the naming cache.

## Method-call dispatch & overload resolution

The order in which a call picks its lowering, and the shared tail `finish_method_call` (with its
`ReceiverSource` of `Value` or `SynthAlloc`), are in
[`method-call-dispatch.md`](method-call-dispatch.md). This section covers only the choice among overloads.

### Overload scoring

`resolve_overload` (`expr/dispatch/calls/args/resolution.rs`) walks `base_chain(class)`, most-derived first,
and picks in each class the tightest-scoring overload whose user-visible parameters accept the arguments.

```
  for C in base_chain(class):                        (bounded against a cycle)
      score every overload C declares under the name
        ├─ every argument Exact (identity or subclass)   ─▶ ArgMatch::Exact
        ├─ at least one needed a numeric widening        ─▶ ArgMatch::Widened
        └─ any argument incompatible, or arity differs   ─▶ dropped
      any left?  yes ─▶ lowest score, first declared on a tie ─▶ STOP
                 no  ─▶ next C
  nothing scored ─▶ resolve_method (by name only, for the diagnostic)
```

| Rule | Detail |
|---|---|
| Exact beats Widened | widening is part of resolution, not bolted on afterwards; the widening is whatever `AssignContext::CallArgument` accepts (`i32 → i64`, `i32 → f64`) |
| Nullability is compared before the class chain | `peel_class_id` strips a `Nullable`, so `C \| null` against a `C` parameter would otherwise score exact and declaration order would decide |
| A null-able argument never matches a non-null parameter exactly | a non-null value reaches a nullable parameter as `Widened` |
| A derived class shadows | the most-derived class with any accepting overload wins, even over a better inherited one |
| Ties | the first declared wins; no ambiguity is reported |

`new` constructors use the same per-argument door (`arg_compatibility`) but resolve by arity then
assignability and **refuse** a tie (E0774).

## Memoization

`hir_builder/types/` is stateless: `resolve_type` walks each `AxleType` with no per-type cache.

| Memo | Content | Lifetime |
|---|---|---|
| `GenericsCtx::instances` | `(TypeId template, InstantiationKey) → TypeId`, so `ArrayList<i32>` written twice is one instance | the whole sema run, not scoped |
| `GenericsCtx::abstract_uses` | per generic class, the abstract instances its members named (`Wrapper<T>` in `Box<T>`), rebound at instantiation | the same |

Details: [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md).

Guard: `hir_builder/types/tests.rs` (`named_unknown_emits_e0014_and_returns_error` and siblings),
`types/named_refs.rs` tests.

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — builtin class resolution
- [`../typing/assignability.md`](../typing/assignability.md) — promotion / coercion
- [`lower-ctx.md`](lower-ctx.md) — LowerCtx hosts IdTable + ScopeEnv
- [`method-call-dispatch.md`](method-call-dispatch.md) — the order in which a method call picks its lowering.
