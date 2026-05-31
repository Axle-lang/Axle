# LSP — completion

`completion.rs` dispatches `textDocument/completion` based on the
**syntactic context** at the cursor. The handler scans the rope
back from the cursor (line-limited) to classify the context, then
runs the matching producer. Each context returns only the items
that fit it — member access never proposes statement keywords, a
type position never proposes `let`, and so on.

## Trigger characters

Declared in `server.rs` capabilities:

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
| `AfterDot { receiver_end }` | `<expr>.` | `member_items` — walks the receiver type for fields + methods (with inheritance through `base` + `interfaces`); primitive `string` receivers get the stdlib `stringX` method table |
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
  `base` chain and through each `interface`, capped at depth 8 to
  avoid cyclic graphs; `Struct` returns fields; `Interface` returns
  methods + inherited interface methods; `Enum` returns empty —
  variants are reached through `Enum::Variant`, not `e.Variant`).
- `String` → hardcoded primitive-string method table (mirrors the
  `stringX` free functions registered by sema's
  `expr/dispatch/calls/primitives.rs`).
- `HeapOwned`, `HeapShared`, `Borrow`, `Nullable` → unwrap and
  recurse on the inner type.
- Other primitive scalars → empty (the future numeric `toString` /
  array methods producers will plug in here).

If the receiver expression isn't found (typical when the file is
mid-edit and sema is failing), the handler returns `[]` rather than
guess. The known-limitation here is documented under "Status".

## Import completion (InImport)

The stdlib metadata stores module paths with `/` separators
(`"std/io"`, `"std/core/bits"`); the source-language `use` syntax
uses `::` separators (`use std::io::Console;`). The handler
translates between them in `import_items`.

Given typed `segments = ["std", "core"]` (after `use std::core::|`):

1. Walk every `module` in `stdlib().modules`.
2. If `module.path == "std/core"` exactly → list each export
   (`module.hir.functions`, `module.hir.types`, `module.hir.classes`)
   as a terminal completion item.
3. If `module.path` starts with `"std/core/"` → take the next path
   segment after the prefix and propose it as a `MODULE` item
   (deduplicated across modules under the same parent).

The leading `std` is required by the convention `stdlib().modules`
encodes; user modules aren't crawled yet (planned).

## Snippets

`bare_items` ships snippet templates with placeholders for the
common shapes (`fn`, `class`, `struct`, `for`, `if`, `match`,
`let`). The VS Code extension also contributes its own snippets
(`fn main`, `try / catch`, `defer`, `spawn` / `await`, …) — both
sets converge on the same prefix names where they overlap, so the
user sees one consistent suggestion regardless of source.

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

Implemented for the contexts above. Pending:

- **Last-good-analysis fallback.** Currently `member_items` returns
  `[]` if the current sema run failed (typical right after typing
  `obj.`). The fallback to `last_good_analysis` with span
  invalidation is planned and would let `.` completion work
  through transient parse errors.
- **Cross-file import completion.** Workspace `.axle` modules
  aren't walked — only stdlib modules surface in `use` paths.
- **Numeric / array primitive methods.** The numeric `toString()`
  family and built-in array methods aren't yet in the member-items
  producer.
- **Doc-comments on items.** Items don't carry `documentation`
  payloads yet — `completionItem/resolve` could lazy-populate them.

## See also

- `crates/axle_lsp/src/completion.rs` — implementation
- [`semantic-tokens.md`](semantic-tokens.md) — sibling handler with
  the same span-resolution philosophy
