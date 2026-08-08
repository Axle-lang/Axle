# AST → HIR contract

What sema guarantees when it hands a `HirProgram` to codegen.

## Guarantees

1. **Every `HirNodeId` has a valid source span.** No `Span::dummy()` in production.
2. **All id references are resolved.** Every `TypeId` or `FunctionId` in the HIR points to a populated slot. `assert_well_formed` validates in debug.
3. **`IdTable` is frozen.** No mutation possible after pre-passes.
4. **All types are resolved.** No ambiguous `HirType` (`AxleType::Named { "T" }` that resolves to nothing becomes `HirType::Error`, never silently `Unit` — except in specific stdlib context for non-instantiated generics).
5. **Unlowered shapes are rejected at sema time, with a span.** `HirExprKind::Lambda` / `AsyncBlock`, `HirStmtKind::TryResources`, nested type declarations (`NestedItemRef::Type`), and unschedulable `spawn` targets are caught by the `unsupported_features` check (E0700/E0701/E0703/E0705/E0710–E0713) before codegen — see [`../checks/unsupported-features.md`](../checks/unsupported-features.md). Standalone `RangeBinary` lowers normally (to a range struct value). `HirExprKind::Global` and `HirCallTarget::Import` deliberately reach codegen and, if still present, surface a focused codegen `Internal` leak marker, never a silent crash.
6. **Ownership is annotated.** Every parameter carries its `OwnershipKind`. Every `HirLocal` carries its `SlotClass` (stack/arena/shared/heap) after the `slot_class` pass.
7. **Allocation tier is decided.** Every `new T(...)` is `HirExprKind::{Stack|Arena|Heap|Shared}Alloc`, not an ambiguous placeholder.
8. **Call targets are typed.** `HirCallTarget::{Function|Method|TraitMethod|Builtin|Constructor|VectorBuiltin|Indirect|Import}` exhaustively covers call sites (`VectorBuiltin` carries the `{ shape, op }` payload sema's `vector_builtins` dispatch builds — see [`../../simd/builtins.md`](../../simd/builtins.md)). **Struct methods** ride the same `HirCallTarget::Method { class, method }` as class methods: `HirTypeDef::Struct` carries a `methods: Vec<FunctionId>` (`MethodId.0` indexes it) and a `method_tables` entry, so `resolve_method` / codegen `resolve_method_with_id` resolve a struct receiver identically. The difference is value semantics: a struct is bare `User(id)`, so `finish_method_call` wraps the instance receiver in `&receiver` (`AddrOf`, typed `HeapOwned<User>`) — the injected `self` is a pointer to the caller's storage, which makes a `mut self` write visible and keeps dispatch static (no vtable / RTTI tag). An associated function (no `self` receiver, called `Struct::assoc(…)`) lowers to a `StaticMethod` with no receiver. Instance vs associated is decided by the parser-encoded `self` receiver (a leading `self`-named, `AxleType::Inferred`-typed parameter), stripped by `convert_struct_method`. **Enum methods** ride the identical machinery: `HirTypeDef::Enum` also carries `methods: Vec<FunctionId>` + a `method_tables` entry, so an enum receiver resolves through the same path. The one difference from structs is that an enum receiver is passed **by value** (not `&receiver`): `convert_enum_method` injects the receiver as a `with_value_self(User(enum))` parameter, so `self` lowers to a `Param` read of the enum value — the enum-typed scrutinee that `match self` matches on the variant tag directly. A `mut self` enum body therefore mutates its local copy only.
9. **`may_throw` is precomputed.** After `hir_analyses::may_throw`, every `HirFunction.may_throw` is settled.
10. **Errors sorted deterministically.** When `analyze_with_opts` returns `Err(vec)`, the vec is sorted by `(span.start, code)`.
11. **Identifier spans are exposed for LSP-shaped consumers.**
    `HirCallExpr.callee_span` points at the callee identifier alone
    (the `f` in `f(a, b)`, the `m` in `obj.m(x)`, the `Foo` in
    `new Foo()`) — not the whole call expression.
    `HirStructInit.name_span` points at the type identifier in
    `Foo { … }`. Every `HirTypeDef::{Struct, Class, Exception, Trait,
    Enum, Alias}` carries a `span: Span` covering the declaration head
    (the `class Foo` / `struct Bar` / `exception E` / `trait I` /
    `enum E` / `type A = …`). Sema-synthesised calls (refcount inc/dec, ctor
    inserts, trivial inliner, string-concat lowering, abs idiom)
    fall back to the enclosing expression span; their nodes carry
    `SourceId::ANONYMOUS` so LSP cross-source filters drop them
    cleanly. See [`../../lsp/identifier-spans.md`](../../lsp/identifier-spans.md).

12. **A read-modify-write on an indexed place is one HIR node.** `a[e] op= v`
    and the long-hand `a[e] = a[e] OP v` both reach codegen as
    `HirExprKind::Compound { op, target: Index { .. }, value }`, so the place
    is resolved once — one evaluation of `e`, one bounds guard, one address,
    then load / apply / store. `hir_builder::expr::assignment::rmw` performs
    the long-hand rebuild, after the target and value are lowered and gated,
    so it changes no diagnostic. It fires only when the rebuild is
    observationally identical: the place's sub-expressions must sit inside a
    re-evaluation-free grammar (bindings, literals, field / index / length
    reads, casts, eager operators — never a call, store, allocation or
    short-circuit), the element type must be numeric (no retain / release to
    gain or lose), the place must be the binary's **left** operand, and the
    operator must be one whose compound lowering is bit-identical to the
    stand-alone one (`+ - *` and the bitwise family; `/` and `%` are excluded
    because the compound path pins `ScalarSignedness::Signed` and always
    emits the divisor guard). A side-effecting index (`a[f()] = a[f()] + 1`)
    keeps both evaluations — that is the plain assignment's semantics.

## What codegen can take for granted

- No need to re-typecheck. All types are correct.
- No need to re-resolve ids. All `TypeId`/`FunctionId` are valid.
- Expr/stmt dispatchers have **no** wildcard — adding a HIR variant breaks compilation until handled.
- Shapes codegen can't lower are rejected upstream by sema's `unsupported_features` check with a span (E0700-family); any residual `CodegenError::Unsupported` site is an explicit loud-fail (never silent) and is capped by `tools/watchdogs/check_unsupported_in_codegen.sh`.

## What can still reach codegen malformed

- Bugs in a new sema pass. That's why `assert_well_formed` exists: in debug, panic if an id reference is broken. In release, sema ships a typed error and codegen raises `Internal`.

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — pass ordering
- [`../../codegen/pipeline/dispatch.md`](../../codegen/pipeline/dispatch.md) — exhaustiveness invariant codegen side
- [`../../lsp/identifier-spans.md`](../../lsp/identifier-spans.md) — identifier-span guarantees (callee_span / name_span / HirTypeDef.span) and the LSP consumers
- `crates/0-base/axle_hir/README.md` — HIR variants (step 2)
