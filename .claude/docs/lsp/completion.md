# LSP — completion

`completion/` dispatches `textDocument/completion` based on the
**syntactic context** at the cursor. `context::detect_context`
classifies the cursor from a lightweight rope scan, then each context
is served by a focused submodule. Each context returns only the items
that fit it — member access never proposes statement keywords, a
type position never proposes `let`, and so on.

## Module decomposition

| Module | Serves |
|---|---|
| `mod.rs` | The dispatch (`items`), ranking (`rank::{LOCAL, USER, SNIPPET, KEYWORD, STDLIB}` — a leading digit on `sort_text` groups items), label dedup, doc markup, and the two **analysis selectors**: `names_analysis` (current **or last-good** — names stay valid across a broken edit) and `current_analysis` (current only — required for offset-sensitive queries). |
| `context.rs` | `detect_context` — the rope scan that classifies the cursor. |
| `members.rs` | `member_items` (`receiver.\|`) + `scoped_items` (`Namespace::\|`). |
| `import.rs` | `import_items` — `use a::b::\|` stdlib paths **and local project modules** (via `axle_project`); stdlib leaf exports drill down `SYMBOL_PREFIX_DEPTH = 2` segments. |
| `scope.rs` | `bare_items` / `type_position_items` / `new_position_items` — keywords, snippets, in-scope locals/params (via the enclosing function at the cursor), user symbols, the stdlib surface (with auto-import `additionalTextEdits` for stdlib types not yet `use`d). |
| `type_ref.rs` | Rendering of the pre-sema stdlib `HirTypeRef` surface. |

## Trigger characters

Declared in `capabilities.rs`:

```rust
trigger_characters: Some(vec![".".into(), ":".into()])
```

`.` fires member completion. `:` fires twice during `::` typing —
once on each colon — and the context detector recognises the
combined `::` from the rope, dispatching to scoped-path or import
completion as appropriate.

## Contexts

| Variant | Trigger | Producer |
|---|---|---|
| `AfterDot { receiver_end }` | `<expr>.` | `member_items` — walks the receiver type for fields + methods (with inheritance through `base` + `traits`); primitive `string` and numeric receivers get the `axle_hir::primitive_methods` tables |
| `AfterScope { namespace_text }` | `<Ident>::` | `scoped_items` — enum variants (user enum), or stdlib-class method names |
| `InImport { segments }` | line starts with `use ` | `import_items` — child modules at the typed prefix, then exports at the leaf level |
| `AfterColon` | preceded by `:` (not `::`) | `type_position_items` — primitives + user types + stdlib types only; no statement keywords |
| `AfterNew` | preceded by the word `new` | `new_position_items` — user + stdlib classes only |
| `BareIdent { prefix }` | none of the above | `bare_items` — keywords + snippet templates + user symbols + stdlib prelude |
| `InString` | inside a `"…"` literal on the line | `[]` (no completion) |
| `InComment` | line contains `//` before the cursor | `[]` (no completion) |

## Receiver type resolution (AfterDot)

`member_items` requires the type of the receiver expression. The
handler walks the cached HIR with `ExprByEndFinder { target_end:
receiver_end, source: …}`, picking the deepest `HirExpr` whose
`span.end() == receiver_end`. The expression's `ty` field then
drives the producer:

- `User(TypeId)` → resolve `hir.types[id]`, dispatch on the variant
  (`Class` returns fields + methods + inherited members up the
  `base` chain and through each `trait`, capped at depth 8 to
  avoid cyclic graphs; `Struct` returns fields; `Trait` returns
  methods + inherited trait methods; `Enum` returns empty —
  variants are reached through `Enum::Variant`, not `e.Variant`).
- `String` → the `axle_hir::primitive_methods::STRING_METHODS` table —
  the same SSOT sema dispatches against in
  `expr/dispatch/calls/intrinsics/primitives.rs`, so what completes and what
  type-checks cannot drift.
- `HeapOwned`, `HeapShared`, `Borrow`, `Nullable` → unwrap and
  recurse on the inner type.
- Numeric scalars and `bool` (`i32` / `i64` / `f64` / `bool`) →
  `NUMERIC_METHODS` filtered to that exact receiver type — the whole
  numeric method surface (`sqrt` / `abs` / `min` / `isNaN` / `toHex` /
  `toString` / …), not just `toString()`. The filter is exact-equality
  on the receiver, matching sema's own keying, so `i32` never offers
  an `f64` row.

If the receiver expression isn't found (typical when the file is
mid-edit and sema is failing), the handler returns `[]` rather than
guess. The known-limitation here is documented under "Status".

## Import completion (InImport)

The stdlib metadata stores module paths with `/` separators
(`"std/io"`, `"std/core/bits"`); the source-language `use` syntax
uses `::` separators (`use std::io::File;`). The handler
translates between them in `import_items`.

Given typed `segments = ["std", "core"]` (after `use std::core::|`):

1. Walk every `module` in `stdlib().modules`.
2. If `module.path == "std/core"` exactly → list each export
   (`module.hir.functions`, `module.hir.types`, `module.hir.classes`)
   as a terminal completion item.
3. If `module.path` starts with `"std/core/"` → take the next path
   segment after the prefix and propose it as a `MODULE` item
   (deduplicated across modules under the same parent).

Exports are proposed once at least `SYMBOL_PREFIX_DEPTH = 2` segments
are typed, so `use std::|` lists modules only and `use std::core::|`
starts mixing in the leaf symbols. `use crate::…::|` lists **local
project modules**, resolved through the document's `axle_project`
model.

## Snippets

`bare_items` ships snippet templates with placeholders for the
common shapes (`fn`, `class`, `struct`, `for`, `if`, `match`,
`let`), plus the annotated shapes (`main`, `slit`, `try`,
`defer`, `spawn`, `extern`, …). The VS Code extension contributes
no snippets of its own: it renders the server's set and filters it
client-side on the `axle.completion.snippets` setting.

## Keyword filtering by context

`bare_items` returns the full keyword list. The other producers
return zero keywords — member access, scoped paths, imports, type
positions, and `new` positions never want statement / declaration
keywords mixed in. `AfterColon` returns primitives only (`i32`,
`string`, …) under `CompletionItemKind::KEYWORD` so the editor
treats them visually as keywords without inviting `let` / `if`.

## Synthetic symbol filtering

Compiler-synthesised functions (`Class::__ctor`, `Class::__dtor`)
must never appear in completion lists. The handler filters via
`axle_hir::naming::is_synthetic_function(&f.name)`. Stdlib class
methods exposed as mangled `Class.method` free functions are
filtered out of `BareIdent` so they only show up through `.`
completion on a typed receiver.

## Status

Implemented for the contexts above. The **name-level** producers
(scope / import) fall back to `last_good_analysis` via
`names_analysis`, so identifier completion survives a broken edit;
the **offset-sensitive** producers (member access, in-scope locals)
require `current_analysis` and return `[]` while the file doesn't
compile — byte offsets from a stale analysis would resolve the wrong
receiver. Stdlib items carry Markdown `documentation` from the
embedded metadata (`doc_markup`); the initial list ships a compact
`data` descriptor per item and the stdlib doc text is fetched lazily
in `completionItem/resolve` (`completion::resolve`), so a large
prelude doesn't pay the doc-render cost up front. Pending:

- **Built-in array methods** aren't in the member-items producer.

## See also

- `crates/6-tools/axle_lsp/src/completion/` — implementation
- [`semantic-tokens.md`](semantic-tokens.md) — sibling handler with
  the same span-resolution philosophy
