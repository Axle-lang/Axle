# LSP — semantic tokens

**What it is.** The colouring of names and keywords sent to the editor. **Why it matters.** The token types are a fixed legend, so the colour of a word follows what the server decided it is: sema's verdict where one exists, the lexer's otherwise. **How to use it.** Read the legend, then the layer that produces the token you care about.

The `semantic_tokens/` module (`mod.rs`, `collector.rs`, `decls.rs`, `exprs.rs`, `bindings.rs`, `lexical.rs`, `encode.rs`, `legend.rs`) emits one token per classifiable span. The wire format is the LSP `Vec<u32>` of 5-tuples `(deltaLine, deltaChar, length, tokenType, tokenModifiers)`, delta-compressed against the previous token.

```text
semanticTokens/full | range (uri, [range])
        │
        ▼
semantic_tokens::tokens | tokens_in_range          (semantic_tokens/mod.rs)
        │
        ├─ TokenCollector                          (collector.rs)
        │     1. HIR layer, what sema decided
        │          decls.rs     declaration names: types, fields, parameters, locals
        │          exprs.rs     uses: locals, calls, fields, literals, scoped paths
        │          bindings.rs  which locals and parameters the body may write
        │     2. lexical layer, what only the text says   (lexical.rs)
        │          keywords, primitive types, annotations, type names in annotations
        │     push_mod keeps only spans of this document
        │
        └─ TokenCollector::encode                  (encode.rs)
              span → UTF-16 (line, column, length); drop multi-line and empty tokens
              range only: keep the window's lines
              stable sort, drop duplicates (the first token of a position wins), delta-encode
        ▼
SemanticTokens: 5-tuples (deltaLine, deltaStart, length, type, modifiers)
```

## Legend (21 token types, ordered)

The order is `Tok::ALL` in `legend.rs`; a `tok_all_in_discriminant_order` test enforces `ALL[i] as u32 == i`. Indices 0 to 14 are the original legend and never move. Indices 15 to 20 were appended.

| Index | Id | Kind | Source |
|---:|---|---|---|
| 0 | `variable` | standard | `HirExprKind::Local`; `Global` with the `readonly` modifier; a local's declaration |
| 1 | `parameter` | standard | `HirExprKind::Param`; a parameter's declaration |
| 2 | `function` | standard | `Call(Function)`, `Call(Builtin)`, `Call(VectorBuiltin)`, on `callee_span` (a static-path callee splits, see "Static-path call split") |
| 3 | `method` | standard | `Call(Method { … })`, `Call(TraitMethod { … })`, on `callee_span` |
| 4 | `property` | standard | `Field`, `SafeField`, a field declaration, a scoped-path leaf when the namespace isn't an enum |
| 5 | `type` | standard | a type `alias`; the fallback for a `TypeId` outside the table |
| 6 | `string` | standard | `StringLiteral`, `CharLiteral` |
| 7 | `number` | standard | `IntLiteral`, `FloatLiteral` |
| 8 | `keyword` | standard | every reserved word that has no type of its own below, from the lexical layer |
| 9 | `class` | standard | `class` and `exception` types: declaration head, `StructInit`, `Call(Constructor)`, scoped-path namespace, a name in a type position |
| 10 | `interface` | standard | `trait` types, same sites |
| 11 | `enum` | standard | `enum` types and their scoped-path namespace, same sites |
| 12 | `enumMember` | standard | a variant declaration; a scoped-path leaf when the namespace is an enum |
| 13 | `namespace` | standard | Reserved for `use std::…` path tokens. Not emitted (see limits). |
| 14 | `typeParameter` | standard | the declaration `T` of `fn id<T>` / `class Box<T>` (HIR layer, with `declaration`); every other spelling of `T` in the document (lexical layer) |
| 15 | `struct` | standard | `struct` types, same sites as `class` |
| 16 | `decorator` | standard | an annotation, `@` included: `@float(fast)` paints `@float` |
| 17 | `builtinType` | custom | a primitive scalar (`i8` … `u64`, `f32`, `f64`, `bool`, `char`, `string`) and a SIMD sugar spelling (`i32x4`) |
| 18 | `selfKeyword` | custom | `self`, in the signature and in the body |
| 19 | `boolean` | custom | `true`, `false` |
| 20 | `nullLiteral` | custom | `null` |

A custom id is one no standard list carries. The client maps it to a scope; a client that does not know it paints nothing, so the TextMate grammar stays the floor. See [`vscode-extension.md`](vscode-extension.md).

## Modifiers (11, ordered by bit)

`Mod::ALL` in `legend.rs` (bit `i` = `1 << i`), advertised so a client can resolve each token's `token_modifiers_bitset`. Bits 0 to 5 are the original legend and never move. Bits 6 to 10 were appended.

| Bit | Id | Kind | Carried by |
|---:|---|---|---|
| 0 | `declaration` | standard | the name that introduces a binding or a type |
| 1 | `definition` | standard | a function with a body; a trait method with a default |
| 2 | `readonly` | standard | a top-level `const` global, at its declaration and at each read |
| 3 | `static` | standard | a `static fn` class method |
| 4 | `async` | standard | **Advertised, never emitted**: the bit keeps its position |
| 5 | `abstract` | standard | a trait method contract with no default |
| 6 | `mutable` | custom | a `var` local or a `mut` parameter, at its declaration and at every use |
| 7 | `defaultLibrary` | standard | **Advertised, never emitted** (see limits) |
| 8 | `controlFlow` | custom | `if else match for while do break continue return try catch finally throw defer await` |
| 9 | `unsafe` | custom | the `unsafe` keyword |
| 10 | `ownership` | custom | `own mut var drop` |

The legend is the public contract between the server and any client. **Re-ordering or removing indices is breaking.** New types and modifiers append to the end. Two tests (`legend_keeps_the_original_types_and_appends_the_new_ones`, `legend_keeps_the_original_modifiers_and_appends_the_new_ones`) pin the whole list, and the `server/capabilities.rs` test pins that the advertised legend carries the custom ids.

## The HIR layer

The HIR layer transcribes what sema stamped. It owns the declaration and use sites of names that resolve to something: a local, a call target, a field, a struct literal, a scoped path.

### Span selection rules

For nodes whose source span covers more than the identifier (calls, struct literals, scoped paths), the LSP paints **only** the identifier. Otherwise function-blue spills onto parentheses and arguments, and type-colour onto field initialisers. Sema guarantees three identifier-only spans the LSP keys off:

| Node | Identifier span | Whole-expression span |
|---|---|---|
| `HirCallExpr` (any target) | `call.callee_span` | `expr.span` |
| `HirStructInit` | `s.name_span` | `expr.span` |
| `HirTypeDef::*` | none: `def.span` is the declaration's **first token** (`class`, `pub`, `@`) | n/a |

A declaration's stamped span is its first token, not its name. That is true of a type head, a field (`pub(file) v : T` stamps `pub`), a trait method (`fn`), an enum variant and a parameter (`mut b : T` stamps `mut`).

`decls.rs` therefore never paints the stamped span: it re-lexes a window from it and paints the first identifier spelled like the declared name (`binding_name_span`). Painting the stamped span would put the type colour on the keyword and hide the keyword's own colour.

The same recovery applies to a local (its span covers the whole `let` statement) and a global (its span covers the `let` / `const` keyword). A span from another source (a stdlib or synthesised declaration) yields no name and no token, because its offsets index a different text.

For `ScopedPath { namespace, name }` the HIR carries a single span covering `Type::Name`. The collector splits it on `::` so each segment becomes a distinct token. See `TokenCollector::push_scoped_path`.

**Static-path call split.** A static-path callee (`Console::print`, `Random::nextI32`) has a `callee_span` that covers the whole `Type::method` run, so painting it as one token would colour the type head like the method leaf.

`push_callee` splits the span at the **last** `::`: the head takes its type kind (`named_type_token`, defaulting to `class`) and the leaf takes the call's `function` or `method`. A bare callee (`add`) has no `::` and emits one token.

Both halves are rebuilt with `Span::with_source` carrying the original `SourceId`. A plain `Span::new` would stamp `SourceId::ANONYMOUS`, which the cross-source guard filters out, silently dropping the token.

For nodes whose span already equals the identifier (`Local`, `Param`, `Field`, literals, `self`), the collector pushes `expr.span` directly.

### Type classification

Every type-shaped token for a `TypeId` goes through one function, `Tok::of_type_def` in `legend.rs`:

```rust
match def {
    HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => Tok::Class,
    HirTypeDef::Struct { .. } => Tok::Struct,
    HirTypeDef::Trait { .. } => Tok::Interface,
    HirTypeDef::Enum { .. } => Tok::Enum,
    HirTypeDef::Alias { .. } => Tok::Type,
}
```

The match is exhaustive, so a new `HirTypeDef` variant must be given a colour. A use site, a path head and a name in a type position never disagree, because all three read this function. Themes that tell `class` from `struct`, `interface` and `enum` pick the difference up through `contributes.semanticTokenScopes` in the VS Code manifest.

### Mutable bindings

`bindings.rs` answers "may the body write this name" from two stamped facts, never from the spelling:

| Name | Fact | Result |
|---|---|---|
| a local | the `HirVariableDecl` that binds it has `Mutability::Mutable` (`var`) | `mutable` |
| a parameter | `HirParameter::ownership` is `OwnershipKind::Mutable` (`mut`) | `mutable` |
| `self` | not tracked: it has its own type, `selfKeyword` | none |

A local is found through the declaration that binds it, never by position in `HirFunction::locals`, which has holes. The set is rebuilt for each function. A lambda body gets an empty set, because its locals are not tracked, so a `var` inside a lambda is not marked.

## The lexical layer

`lexical.rs` re-lexes the document with the compiler's lexer (`tokenize_recovering`, which keeps the valid tokens around a character it rejects) and paints what no HIR node stands for.

| Word | Token |
|---|---|
| a reserved word of `KEYWORDS` | `keyword` |
| `if else match for while do break continue return try catch finally throw defer await` | `keyword` + `controlFlow` |
| `unsafe` | `keyword` + `unsafe` |
| `own mut var drop` | `keyword` + `ownership` |
| `self` | `selfKeyword` |
| `true`, `false` | `boolean` |
| `null` | `nullLiteral` |
| `void` | `keyword` |
| a primitive type, `i32x4` | `builtinType` |
| `@name`, the `@` adjacent to the name | `decorator` over both |
| the `is` of `!is` | `keyword` |
| an identifier equal to a registered type's bare name | the type's kind (`Tok::of_type_def`) |
| an identifier equal to a generic parameter declared in this document | `typeParameter` |

A keyword added to the lexer and not to `keyword_kind` is caught by a test that feeds every `KEYWORDS` entry to it.

**What the lexer settles that the HIR cannot.** A keyword inside a string literal or a comment is not a token, so it is never painted. A name written in a type position (`x : Foo`, `class A extends B : T`, a generic argument, a cast) has no HIR node, so it is matched by name.

**Type-name precision.** The match rests on the surface convention: a type is PascalCase and a binding camelCase, as `type_refs.rs` documents. A registered type's bare name drops the crate path and the generic arguments (`Box` for `mathx::Box<i32>`).

A binding that no HIR token covers and that is spelled like a type would be painted as the type. The HIR layer covers every local, parameter and field declaration, so the edge needs an unusual spot, such as a lowercase `type` alias that is also a name elsewhere.

**SIMD sugar** mirrors the parser's decoder: `<numeric scalar>x<lanes>` with the lane counts of `axle_common::limits::SIMD_SURFACE_LANE_COUNTS`, the table the parser reads too (2, 4, 8, 16, 32 or 64). `i32x5` and `boolx4` stay ordinary names.

### Overlap rule: the HIR wins

The collector pushes the HIR tokens first and the lexical ones last. The encoder sorts stably and drops a token equal to the one before it in line, column and length, so at one extent the first token pushed is the one sent.

A lexical token never replaces a token sema decided that way. A field named like a class is a `property`, not a `class`. Two tokens that start together with different lengths are both sent (see the limits).

Order is the whole mechanism. Moving the lexical pass before the HIR walk reverses the rule.

Guard: `hir_token_wins_over_the_lexical_guess_on_the_same_spelling` is the test that goes red.

## Cross-source guard

Synthesised HIR nodes (refcount inc/dec, ctor / dtor inserts, inlined bodies) carry spans with `SourceId::ANONYMOUS` or a source id that differs from the document being rendered. `push()` filters those out (`push_mod`, which `push` calls): only spans whose `source()` matches the document's `source_id` and is non-anonymous reach the wire. The lexical layer lexes with that same `SourceId`, so its tokens pass the guard.

## Single-line constraint

The LSP delta-encoded format can't span multiple lines per token. `TokenCollector::encode` drops any candidate whose start and end resolve to different lines (multi-line string literals, multi-line method-call chains). The split-on-`::` for scoped paths is single-line by construction.

## Wire encoding

`TokenCollector::encode`:

1. Resolves each `RawToken { span, ty, mods }` to `(line, character, length, type)` via `SourceMap::span_to_lsp_range`, the one UTF-16-aware conversion the diagnostics path already uses. A line containing multi-byte characters before (or inside) a token shifts neither its column nor its length: the wire counts UTF-16 code units, not bytes. Tokens whose start and end land on different lines are dropped, and zero-length tokens are skipped.
2. For a `range` request, keeps only tokens on a line inside the requested window.
3. Sorts stably by `(line, character)` and drops duplicate tokens (same line, column and length), keeping the first.
4. Emits deltas. The first token's `deltaLine` / `deltaStart` are absolute; subsequent ones are relative to the previous token.

## Status

Implemented for the legend above. `semanticTokens/range` is served (`range: Some(true)` in capabilities; `semantic_tokens::tokens_in_range` shares the full walk and encoding, filtered to the requested line window). A document with no analysis yields no token at all, the lexical ones included (see limits).

## See also

- [`identifier-spans.md`](identifier-spans.md): the sema-side contract that powers the identifier-only painting
- [`vscode-extension.md`](vscode-extension.md): the client's mapping of these ids to scopes and theme colours
- `crates/6-tools/axle_lsp/src/semantic_tokens/`: implementation

## Limits / Uncabled

| Item | State | Evidence |
|---|---|---|
| `defaultLibrary` modifier | Unwired | `crates/6-tools/axle_lsp/src/semantic_tokens/legend.rs` (`Mod::DefaultLibrary` sits in `Mod::ALL` and is set by no token). Sema stamps an origin fact only on a class: `crates/0-base/axle_hir/src/program/facts/class_facts.rs`. |
| Operator tokens | Not started | `crates/6-tools/axle_lsp/src/semantic_tokens/lexical.rs` (`keyword_kind` returns `None` for every operator). |
| Analysis absent | Not finished | `crates/6-tools/axle_lsp/src/semantic_tokens/mod.rs` (`build` returns the empty result before the lexical layer runs). |
| `semanticTokens/full/delta` | Not started | `crates/6-tools/axle_lsp/src/server/capabilities.rs` (`range: Some(true)` is the only token option; no delta option). |
| `namespace` tokens for `use std::…` path segments | Unwired | `crates/6-tools/axle_lsp/src/semantic_tokens/legend.rs` (`Tok::Namespace` appears in `Tok::ALL` and `lsp_type` only). |
| Lambda locals | Not finished | `crates/6-tools/axle_lsp/src/semantic_tokens/collector.rs` (`visit_lambda` sets `Bindings::default()`). |
| Multi-line tokens | Not finished | `crates/6-tools/axle_lsp/src/semantic_tokens/encode.rs` (a token spanning two lines is skipped). |
| Overlapping tokens of different length at one start | Not finished | `crates/6-tools/axle_lsp/src/semantic_tokens/encode.rs` (`dedup_by_key` compares line, column and length only). |
