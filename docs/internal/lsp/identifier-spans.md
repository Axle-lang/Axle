# LSP — identifier spans on the HIR

**What it is.** The contract by which sema stamps the span of just the identifier in a call, a struct literal or a type declaration.

**Why it matters.** Highlighting and go-to-definition need the name, not the whole expression. A span over `f(a, b)` would paint the parentheses and the arguments too, and a "go to the callee" handler would land on the wrong range.

**How to use it.** Read the [contract](#contract) to see which field carries which identifier, then the [helper](#helpers-on-hirprogram) that reads it.

## Why three identifier-only spans

Several position-dependent handlers need to refer to **just the identifier portion** of a compound expression:

```text
f(a, b)            callee_span  →  f
obj.m(x)           callee_span  →  m
new Foo()          callee_span  →  Foo
Foo { x: 1 }       name_span    →  Foo
class MyClass { … }  def.span   →  class MyClass   (the declaration head)
```

The whole-expression span that sema attaches to each node is not enough. Painting `f(a, b)` in function colour spills the colour onto the parentheses and the arguments, and a handler that jumps to the callee's declaration would use the outer span by mistake.

Sema therefore guarantees three identifier-only spans on the HIR: one for calls, one for struct literals, and one per type declaration.

## Contract

| Field | Type | Source | Meaning |
|---|---|---|---|
| `HirCallExpr.callee_span` | `Span` | AST `FunctionCall { callee }` span for free functions, constructors and builtins; AST `MethodCall.method_span` for `obj.m(args)` | Span of the callee identifier alone. |
| `HirStructInit.name_span` | `Span` | AST `ExpressionKind::StructInit { name_span }` | Span of the type identifier in `Foo { … }`. |
| `HirTypeDef::{Struct,Class,Exception,Trait,Enum,Alias}.span` | `Span` | The declaration span passed down by the `lower_decls` pre-pass | Span of the declaration head, read through `HirProgram::type_def_span`. |

Sema-synthesised call nodes have no source identifier. They are the reference-count increments and decrements, the constructor and destructor inserts, the trivial inliner, string concatenation and the abs idiom.

Their `callee_span` falls back to the enclosing expression span, and their span carries `SourceId::ANONYMOUS`. The LSP's cross-source guard drops every span with that source, so these nodes never reach the editor.

An author-written vector builtin (`f32x4::splat(0.0)`) is a user call and keeps its source span.

## AST extensions

Two AST variants carry an identifier-only span:

| Variant | Field | Captured by |
|---|---|---|
| `ExpressionKind::StructInit { name, name_span, fields, spread }` | `name_span: Span` | `parse_identifier_expr` takes `current_span()` before the identifier token is consumed. |
| `ExpressionKind::MethodCall { object, method, method_span, args, generic_args }` | `method_span: Span` | `parse_postfix_dot` takes `previous_span()` straight after `expect_identifier()`. |

`ExpressionKind::FunctionCall { callee, args, generic_args }` needs no new field. The callee is a boxed sub-expression, and it already carries its own span.

## Lowering responsibility

Every sema site that builds a `HirCallExpr` fills `callee_span` explicitly. The main sites:

- `hir_builder/expr/dispatch/calls/path/free_function.rs` uses the callee's span.
- `hir_builder/expr/dispatch/calls/method.rs` threads `method_span` through the method, static-method, string-method and numeric-method paths.
- `hir_builder/expr/dispatch/calls/intrinsics/primitives.rs` receives `callee_span` from `method.rs`.
- `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/mod.rs` falls back to the whole call span. The source shape `f32x4::splat(0.0)` does not recover the boundary between the type and the operation at lowering time.
- `hir_builder/expr/coerce/string_concat.rs` and `hir_passes/numeric/abs_idiom.rs` are sema-synthesised and use the enclosing span.

`HirStructInit.name_span` is filled by `struct_init` in `hir_builder/expr/mem/struct_literal.rs`, from the AST `name_span`.

`HirTypeDef.span` is filled by the type-definition lowerings in `hir_builder/type_def/`, which reuse the `span` that `hir_builder/pre_passes/lower_decls.rs` passes down.

> **Unverified:** the list above names files that exist; the thread of `method_span` through each call path was not traced line by line. The vector-builtin fallback to the whole call span was not traced to the call builder that sets it.

## Helpers on `HirProgram`

Two read-side helpers keep callers from inlining the invariants:

```rust
impl HirProgram {
    /// Span of the declaration head for `id`; `None` for an out-of-range id.
    pub fn type_def_span(&self, id: TypeId) -> Option<Span>;

    /// Resolve `(class, method)` to its `HirFunction`. Covers classes,
    /// exceptions, structs and enums; `None` for a trait, an alias,
    /// or an out-of-range index.
    pub fn resolve_method(&self, class: TypeId, method: MethodId) -> Option<&HirFunction>;
}
```

A third helper, `axle_hir_core::naming::is_synthetic_function`, answers "is this a compiler-synthesised constructor or destructor?" It tests the terminal `::__ctor` or `::__dtor` suffix, so a mid-string occurrence does not match. Completion and rename call it rather than open-coding a string test.

## Consumption status

`callee_span` and `name_span` are consumed by the semantic-tokens collector. It paints calls, constructors and struct literals on the identifier only. A static-path callee such as `Console::print` has a `callee_span` covering the whole `Type::method` run. `push_callee` splits it at the last `::`, so the type head and the method leaf take their own token kinds. See [`semantic-tokens.md`](semantic-tokens.md), section "Static-path call split".

`HirTypeDef.span` is consumed through `type_def_span` by `navigation/goto.rs`, `outline/document_symbols.rs`, `outline/workspace_symbols.rs` and `navigation/type_nav.rs`. Member-less types are therefore reachable and appear in the outline. Type aliases are left out of the outline and of workspace symbols, by design: an alias is a transparent name shortcut.

## Why not extract from the rope?

Reading the identifier from the rope at request time would work for a plain free-function call (`f(`), but it fails in four cases:

- a method call (`obj.m(`) whose receiver is itself a multi-token expression;
- a generic call (`f<T>(`), where the angle brackets complicate the slice;
- a struct literal split by whitespace (`Foo\n  { x: 1 }`);
- a call spread over several lines.

Sema already sees these spans at lowering time, so recording them there costs a few small fields and no work per request. Codegen and the existing sema passes ignore the new spans, so the change does not touch the codegen pipeline.

## See also

- [`semantic-tokens.md`](semantic-tokens.md): the primary consumer of the identifier spans.
- [`hover.md`](hover.md): the expression step of hover resolves through `SpanIndex`.
- [`../sema/lowering/ast-to-hir-contract.md`](../sema/lowering/ast-to-hir-contract.md): sema's full set of HIR guarantees.
- `crates/0-base/axle_hir/src/expr/payloads/`: field definitions, one file per payload family.
- `crates/0-base/axle_hir/src/program/model/type_defs/type_def.rs`: the `HirTypeDef` shape.
- `crates/0-base/axle_hir/src/program/query/queries.rs`: the helpers.
- [`../frontend/parse-errors.md`](../frontend/parse-errors.md) — the spans a parse error carries, and how the parser recovers.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Vector builtins (`f32x4::splat(0.0)`) | `callee_span` is the whole call span, so the type and the operation are not coloured apart. | `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/mod.rs`, when the identifier boundary is recorded at lowering. |
| Type aliases in the outline and workspace symbols | Omitted by design, not a gap. | Not planned. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `HirTypeDef.span` is consumed through `type_def_span` by `navigation/goto.rs`, `outline/document_symbols.rs`, `outline/workspace_symbols.rs` and `navigation/type_nav.rs`. | Those four are not the full set: hover, rename, code lens and type hierarchy read it too. | missing | `crates/6-tools/axle_lsp/src/hover.rs` (`hover_declaration`), `crates/6-tools/axle_lsp/src/navigation/rename.rs` (`refuse_if_synthetic`), `crates/6-tools/axle_lsp/src/outline/code_lens.rs`, `crates/6-tools/axle_lsp/src/navigation/type_hierarchy.rs` |

