# LSP — semantic tokens

**What it is.** The colouring of identifiers and keywords sent to the editor. **Why it matters.** The token types are a fixed legend, so the colour of a name follows what sema decided it is. **How to use it.** Read the legend, then the span rules for the token you care about.

The `semantic_tokens/` module (`mod.rs`, `collector.rs`, `decls.rs`,
`exprs.rs`, `encode.rs`, `legend.rs`) walks the cached HIR and emits
one token per classifiable node. The wire format is the LSP `Vec<u32>` of
5-tuples `(deltaLine, deltaChar, length, tokenType, tokenModifiers)`
delta-compressed against the previous token.

```text
semanticTokens/full | range (uri, [range])
        │
        ▼
semantic_tokens::tokens | tokens_in_range          (semantic_tokens/mod.rs)
        │
        ├─ TokenCollector walks the cached HIR     (collector.rs)
        │     decls.rs   declarations: names, parameters, locals, generic parameters
        │     exprs.rs   uses: locals, calls, fields, literals, scoped paths
        │     push_mod   keeps only spans of this document
        │
        └─ encode_tokens                           (encode.rs)
              span → UTF-16 (line, column, length); drop multi-line and empty tokens
              range only: keep the window's lines
              sort, de-duplicate, delta-encode
        ▼
SemanticTokens: 5-tuples (deltaLine, deltaStart, length, type, modifiers)
```

## Legend (15 token types, ordered)

The order is `Tok::ALL` in `legend.rs` (a `tok_all_in_discriminant_order`
test enforces `ALL[i] as u32 == i`).

| Index | Token type | Source |
|---:|---|---|
| 0 | `VARIABLE` | `HirExprKind::Local`; `Global` with the `readonly` modifier |
| 1 | `PARAMETER` | `HirExprKind::Param` |
| 2 | `FUNCTION` | `Call(Function)`, `Call(Builtin)`, `Call(VectorBuiltin)` — emitted on `callee_span` (a static-path callee splits, see "Static-path call split") |
| 3 | `METHOD` | `Call(Method { … })`, `Call(TraitMethod { … })` — emitted on `callee_span` |
| 4 | `PROPERTY` | `Field`, `SafeField`, scoped-path leaf when the namespace isn't an enum |
| 5 | `TYPE` | `StructInit` of a struct, scoped-path namespace when it's a non-enum non-class type |
| 6 | `STRING` | `StringLiteral`, `CharLiteral` |
| 7 | `NUMBER` | `IntLiteral`, `FloatLiteral` |
| 8 | `KEYWORD` | `BoolLiteral`, `NullLiteral`, `SelfExpr` |
| 9 | `CLASS` | `User(TypeId)` resolving to `HirTypeDef::Class`; emitted on `StructInit.name_span`, `Call(Constructor).callee_span`, scoped-path namespace |
| 10 | `INTERFACE` (theme: trait) | `User(TypeId)` resolving to `HirTypeDef::Trait` |
| 11 | `ENUM` | `User(TypeId)` resolving to `HirTypeDef::Enum`; scoped-path namespace when it's an enum |
| 12 | `ENUM_MEMBER` | Scoped-path leaf when the namespace is an enum |
| 13 | `NAMESPACE` | Reserved for `use std::…` path tokens. Not emitted (see limits). |
| 14 | `TYPE_PARAMETER` | The name of a generic type parameter at its declaration (`T` in `fn id<T>` / `class Box<T>`), with the `declaration` modifier. Painted by `color_generic_params` in `decls.rs`. |

## Modifiers (6, ordered by bit)

`Mod::ALL` in `legend.rs` (bit `i` = `1 << i`), advertised so a client can
resolve each token's `token_modifiers_bitset`: `declaration`, `definition`,
`readonly`, `static`, `async`, `abstract`.

The legend is the public contract between the server and any client.
**Re-ordering or removing indices is breaking.** New types append to
the end.

## Span selection rules

For nodes whose source span covers more than the identifier (calls,
struct literals, scoped paths), the LSP must paint **only** the
identifier — otherwise function-blue spills onto parentheses and
arguments, type-color spills onto field initialisers, etc. Sema
guarantees three identifier-only spans the LSP keys off:

| Node | Identifier span | Whole-expression span |
|---|---|---|
| `HirCallExpr` (any target) | `call.callee_span` | `expr.span` |
| `HirStructInit` | `s.name_span` | `expr.span` |
| `HirTypeDef::*` | `def.span` (the `class Foo` head) | n/a |

For `ScopedPath { namespace, name }`, the HIR carries a single span
covering `Type::Name`. The token-collector splits it rope-side on
`::` so each segment becomes a distinct token (namespace token +
leaf token). See `TokenCollector::push_scoped_path`.

**Static-path call split.** A static-path callee (`Console::print`,
`Random::nextI32`) has a `callee_span` that covers the whole `Type::method`
run, so painting it as a single `FUNCTION` / `METHOD` token would
mis-colour the type head the same as the method leaf. `push_callee`
therefore splits the span at the **last** `::` rope-side: the head gets
its own kind colour (`named_type_token` resolves `Console` to
class / enum / trait, defaulting to `CLASS`) and the method leaf gets
the call's `leaf_ty` (`FUNCTION` or `METHOD`). A bare callee
(`add`, `print`) has no `::` and emits a single `leaf_ty` token. Both
halves are rebuilt with `Span::with_source` carrying the original
`SourceId` — a plain `Span::new` would stamp `SourceId::ANONYMOUS`,
which the cross-source guard filters out, silently dropping the token.

For nodes whose span already equals the identifier (`Local`,
`Param`, `Field`, literals), the collector pushes `expr.span`
directly.

## Type classification (Class / Trait / Enum / Type)

When the collector emits a type-shaped token for a `TypeId`
(`TokenCollector::type_token_for`), it resolves to the most specific
category the legend offers:

```rust
match self.hir.types.get(id.0 as usize).map(|(_, d)| d) {
    Some(HirTypeDef::Class { .. } | HirTypeDef::Exception { .. }) => Tok::Class,
    Some(HirTypeDef::Trait { .. }) => Tok::Interface,
    Some(HirTypeDef::Enum { .. }) => Tok::Enum,
    _ => Tok::Type, // Struct, Alias, out-of-range
}
```

Themes that distinguish `entity.name.type.class` from
`entity.name.type.trait` from `entity.name.type.enum` pick up
the difference automatically through `contributes.semanticTokenScopes`
in the VS Code extension manifest. See
[`vscode-extension.md`](vscode-extension.md).

## Cross-source guard

Synthesised HIR nodes (refcount inc/dec, ctor / dtor inserts,
inlined bodies) carry spans with `SourceId::ANONYMOUS` or a source
id that differs from the document being rendered. `push()` filters
those out (`push_mod`, which `push` calls) — only spans whose `source()` matches the document's
`source_id` and is non-anonymous reach the wire.

## Single-line constraint

The LSP delta-encoded format can't span multiple lines per token.
`encode_tokens` drops any candidate whose start and end resolve to
different lines (multi-line string literals + multi-line method-call
chains). The split-on-`::` for scoped paths is single-line by
construction.

## Wire encoding

`encode_tokens` :

1. Resolves each `RawToken { span, ty }` to `(line, character,
   length, type)` via `SourceMap::span_to_lsp_range` — the one
   UTF-16-aware conversion the diagnostics path already uses, so a line
   containing multi-byte characters before (or inside) a token shifts
   neither its column nor its length (the wire format counts UTF-16
   code units, not bytes). Tokens whose start and end land on different
   lines are dropped (the delta format can't encode multi-line tokens),
   and zero-length tokens are skipped.
2. For a `range` request, keeps only tokens on a line inside the
   requested window.
3. Sorts by `(line, character)` and drops duplicate tokens, so the delta encoding is monotonic.
4. Emits deltas. The first token's `deltaLine` / `deltaStart` are
   absolute; subsequent ones are relative to the previous token.

## Status

Implemented for the legend above. `semanticTokens/range` is served
(`range: Some(true)` in capabilities; `semantic_tokens::tokens_in_range`
shares the full walk + encoding, filtered to the requested line window).
The items not yet emitted are listed under the limits section at the end of
this page.

## See also

- [`identifier-spans.md`](identifier-spans.md) — the sema-side
  contract that powers the identifier-only painting
- [`vscode-extension.md`](vscode-extension.md) — theme
  configuration on the client side
- `crates/6-tools/axle_lsp/src/semantic_tokens/` — implementation

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `semanticTokens/full/delta` | Not built. The full vector is always sent. | `semantic_tokens/` beside the full walk. |
| `NAMESPACE` tokens for `use std::…` path segments | Type index 13 is in the legend and is never emitted. | The collector, alongside import navigation. |
| Multi-line tokens | Dropped by the wire encoding. | The encoding in `semantic_tokens/`. |

