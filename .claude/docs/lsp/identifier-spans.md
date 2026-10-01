# LSP — identifier spans on the HIR

The LSP's semantic tokens, goto-definition, and several other
position-dependent handlers need to refer to **just the identifier
portion** of a compound expression (the `f` in `f(a, b)`, the
`Foo` in `new Foo { x: 1 }`, the `class MyClass` head in
`class MyClass { … }`). The whole-expression span sema attaches
to each node isn't enough — painting `f(a, b)` in function-blue
spills the colour onto the parens + arguments and breaks any
"goto the callee declaration" handler that uses the call's outer
span.

Sema therefore guarantees three identifier-only spans on the HIR:
one for calls, one for struct literals, and one per type
declaration.

## Contract

| Field | Type | Source | Meaning |
|---|---|---|---|
| `HirCallExpr.callee_span` | `Span` | AST `Expression::FunctionCall { callee }.span` for free fns / constructors / builtins; AST `MethodCall.method_span` for `obj.m(args)` | Span of the callee identifier alone (e.g. `print` in `print("hi")`, `m` in `obj.m(x)`, `Foo` in `new Foo()`). |
| `HirStructInit.name_span` | `Span` | AST `ExpressionKind::StructInit { name_span }` (parser captures it before `expect_identifier()` consumes the name token) | Span of the type identifier in `Foo { … }`. |
| `HirTypeDef::{Struct,Class,Exception,Trait,Enum,Alias}.span` | `Span` | The declaration's span as passed by `passes/lower_decls.rs` | Source span covering the declaration head, exposed via `HirProgram::type_def_span`. Consumed by `goto.rs`, `document_symbols.rs`, `workspace_symbols.rs` and `type_nav.rs` for goto-def landing position and outline range / selection-range (see "Consumption status" below). |

For sema-synthesised call nodes (refcount inc/dec, ctor / dtor
inserts, the trivial inliner, string-concat lowering, abs idiom,
SIMD vector-builtins) the `callee_span` falls back to the
enclosing expression span. These nodes have no source identifier
to point to and the LSP never paints them (their span resolves to
`SourceId::ANONYMOUS` and is filtered out by the cross-source
guard).

## AST extensions

Two AST variants carry an identifier-only span:

| Variant | Field | Captured by |
|---|---|---|
| `ExpressionKind::StructInit { name, name_span, fields }` | `name_span: Span` | Parser's `parse_identifier_expr` captures `current_span()` before reading the identifier token. |
| `ExpressionKind::MethodCall { object, method, method_span, args, generic_args }` | `method_span: Span` | Parser's `parse_member_access` captures `previous_span()` immediately after `expect_identifier()`. |

`ExpressionKind::FunctionCall { callee, args, generic_args }`
already had the span on `callee` (the boxed sub-expression carries
its own span).

## Lowering responsibility

Each sema lowering site that builds a `HirCallExpr` populates
`callee_span` explicitly. The sites are :

- `hir_builder/expr/dispatch/calls/path/free_function.rs` — `callee.span`
- `hir_builder/expr/dispatch/calls/method.rs` — `method_span`
  (threaded from `MethodCall.method_span` through `method_call`,
  `static_method_call`, `try_string_method`, `try_numeric_method`)
- `hir_builder/expr/dispatch/calls/intrinsics/primitives.rs` — receives
  `callee_span` from its caller in `method.rs`
- `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/mod.rs` — falls
  back to `span` (no per-op identifier; the source shape is
  `f32x4.splat(0.0)` and the split between `f32x4` and `splat`
  isn't recovered at lowering time)
- `hir_builder/expr/coerce/string_concat.rs` — sema-synthesised;
  uses the enclosing `span`
- `hir_passes/numeric/abs_idiom.rs` — sema-synthesised; uses the matched
  modulus expression's `span`

`HirStructInit.name_span` is populated in
`hir_builder/expr/mem/allocation.rs::struct_init` from the AST
`name_span` field.

`HirTypeDef.span` is populated by each of the type-def lowering
files in `hir_builder/type_def/` (`class.rs`, `struct_.rs`,
`trait_def.rs`, `enum_.rs`, `alias.rs`), reusing the `span`
parameter the `lower_decls` pre-pass already passes down.

## Helpers on `HirProgram`

Two read-side helpers encapsulate invariants that LSP code (and, in
places, codegen) would otherwise inline. Centralising them keeps
callers from drifting away from the canonical shape.

```rust
impl HirProgram {
    /// Span of the source-declaration identifier for `id` (the
    /// `class Foo` / `struct Bar` / `trait I` / `enum E` /
    /// `type A = …` head). Returns `None` for out-of-range ids.
    /// Used by the LSP for goto-definition and outline so navigation
    /// lands on the type's declaration line rather than its first
    /// child.
    pub fn type_def_span(&self, id: TypeId) -> Option<Span>;

    /// Resolve a `(class, method)` pair to its `HirFunction`,
    /// encapsulating the "MethodId.0 indexes Class.methods
    /// directly" invariant. Returns `None` for non-class types or
    /// out-of-range method indices.
    pub fn resolve_method(
        &self,
        class: TypeId,
        method: MethodId,
    ) -> Option<&HirFunction>;
}
```

A third helper on `axle_hir::naming` covers the
"hide compiler-synthesised functions from LSP surfaces" use case
in one place :

```rust
/// `true` if `name` is a compiler-synthesised ctor or dtor
/// (`Class::__ctor`, `Class::__dtor`).
pub fn is_synthetic_function(name: &str) -> bool;
```

LSP code (completion, code actions, rename, workspace symbols)
calls this rather than open-coding `name.contains("::__")`.

## Consumption status

`callee_span` and `name_span` are fully consumed: the
`semantic_tokens/` collector paints calls / constructors / struct
literals strictly on the identifier, never on the parentheses or
arguments. A static-path callee
(`Console::print`) keeps a `callee_span` covering the whole
`Type::method` run; `collector::push_callee` splits it rope-side
at the last `::` so the type head and the method leaf colour
independently (see [`semantic-tokens.md`](semantic-tokens.md)
§"Static-path call split").

`HirTypeDef.span` (via `type_def_span`) **is** consumed: `goto.rs`,
`document_symbols.rs`, `workspace_symbols.rs` and `type_nav.rs` all
resolve a type to its declaration head through it, so member-less
types are reachable and appear in the outline. Aliases remain
outline-omitted by design.

## Why not extract from the rope?

Reading the identifier substring from the rope at request time
would work for free-function calls (`f(`) but fails on:

- Method calls (`obj.m(`) where the receiver itself may be a
  multi-token expression.
- Generic calls (`f<T>(`) where the `<` / `>` complicate the slice.
- Whitespace-tolerant struct literals (`Foo\n  { x: 1 }`).
- Multi-line calls.

The clean alternative — extending sema to remember the spans it
already saw at lowering time — costs three small fields and zero
runtime work per request. Codegen and every existing sema pass
ignore the new spans (pure additions), so the change is
non-breaking for the codegen pipeline.

## See also

- [`semantic-tokens.md`](semantic-tokens.md) — primary consumer of
  the identifier spans
- [`../sema/lowering/ast-to-hir-contract.md`](../sema/lowering/ast-to-hir-contract.md)
  — sema's full set of HIR guarantees
- `crates/0-base/axle_hir/src/expr/payloads.rs` — field definitions
- `crates/0-base/axle_hir/src/program/model/type_def.rs` — `HirTypeDef` shape
- `crates/0-base/axle_hir/src/program/query/queries.rs` — the helpers
