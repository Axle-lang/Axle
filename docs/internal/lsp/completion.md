# LSP — completion

**What it is.** The list of suggestions the editor shows while the user types. **Why it matters.** The suggestion set depends on the syntax at the cursor, so member access never offers statement keywords and a type position never offers `let`. **How to use it.** Find the cursor's case in the [context table](#contexts); the row names the producer that answers it.

The handler lives in `crates/6-tools/axle_lsp/src/completion/`. It classifies the cursor first, then delegates to one focused submodule per context. Each submodule returns only the items that fit its position.

## Request flow

```text
textDocument/completion (uri, line, character)
        │
        ▼
completion::items(doc, pos, snippets)
        │
        ├─ CompletionContext::detect(rope, pos)  line scan; the lexer answers for comments
        │        │
        │        ▼
        │   CompletionContext
        │        │
        ▼        ▼
   match
        │
        ├─ AfterDot    → members::member_items          receiver: current_analysis, name fallback
        ├─ AfterScope  → scoped::scoped_items           names_analysis
        ├─ InImport    → import::import_items           stdlib metadata, project modules
        ├─ AfterColon  → scope::type_position_items     names_analysis
        ├─ AfterNew    → scope::new_position_items      names_analysis
        ├─ AfterAt     → doc_tags::at_items             tags and annotation names
        ├─ BareIdent   → scope::bare_items              locals: current_analysis; the rest: names_analysis
        └─ InString / InComment → []
```

## Module decomposition

| Module | Serves |
|---|---|
| `mod.rs` | The dispatch (`items`), the ordering enum `CompletionRank`, label dedup, doc markup, and the two **analysis selectors**: `names_analysis` (current **or** last-good, so names stay valid across a broken edit) and `current_analysis` (current only, required for offset-sensitive queries). |
| `context.rs` | `CompletionContext::detect`, which classifies the cursor from the text of its line. |
| `lexical_state.rs` | Whether the cursor sits inside a comment, asked of the lexer. |
| `receiver.rs` | `ReceiverSite::declared_type_of`, the by-name receiver lookup of a half-written `receiver.`. |
| `enclosing.rs` | `ExtentTrust::function_at`, how far a function's extent is believed. |
| `doc_tags.rs` | `at_items` (`@`): doc-comment tags and annotation names. |
| `members.rs` | `member_items` (`receiver.\|`), the receiver-type walk and the built-in properties. |
| `scoped.rs` | `scoped_items` (`Namespace::\|`). |
| `import.rs` | `import_items`: `use a::b::\|` stdlib paths and local project modules (through `axle_project`). |
| `scope.rs` | `bare_items`, `type_position_items`, `new_position_items`: keywords, snippets, in-scope locals and parameters, user symbols, and the stdlib surface with auto-import edits. |
| `snippets.rs` | The snippet table served by `bare_items` only. |
| `type_ref.rs` | Rendering of the pre-sema stdlib `HirTypeRef` surface. |

### The analysis selectors

The two selectors encode the policy that the table above depends on:

- **Name-level** producers (`Namespace::`, import, type and `new` positions, and the user and stdlib names of bare completion) read `names_analysis`. A name still resolves after a broken edit because the last good analysis answers.
- **Offset-sensitive** reads (the receiver of `.`, the in-scope locals of bare completion) read
  `current_analysis` only.
  - A byte offset taken from a stale analysis would resolve the wrong receiver, so these never use
    the last good analysis.
  - Member access falls back to a receiver lookup by name in `names_analysis` when the current
    analysis does not resolve the receiver (see [Receiver type
    resolution](#receiver-type-resolution-afterdot)); in-scope locals are omitted while the file
    does not compile.

## Trigger characters

Declared in `server/capabilities.rs`:

```rust
trigger_characters: Some(vec![".".into(), ":".into()])
```

- `.` fires member completion.
- `:` fires once per colon of `::`. The context detector recognises the combined `::` from the rope and dispatches to scoped-path or import completion.

## Contexts

| Variant | Trigger | Producer |
|---|---|---|
| `AfterDot { receiver_end }` | `<expr>.` | `member_items`: fields and methods of the receiver type, with inheritance through `base` and `traits`. A `string` or numeric receiver also gets its primitive-method rows. |
| `AfterScope { namespace_text }` | `<Ident>::` | `scoped_items`: the variants of a user enum; the `static fn` methods of a user class or exception; the static exports of a stdlib class, and the statics the compiler lowers on that namespace (`naming::COMPILER_STATICS`). |
| `InImport { segments }` | line starts with `use ` | `import_items`: child modules at the typed prefix, then exports at the leaf level. |
| `AfterColon` | `:` not preceded by `:` | `type_position_items`: primitives, user types, stdlib types and classes. |
| `AfterNew` | the word `new` before the cursor | `new_position_items`: user classes and exceptions, and stdlib classes. |
| `AfterAt` | `@` before the cursor | `doc_tags::at_items`: doc-comment tags and annotation names. Fires inside `///` comments as well as in code. |
| `BareIdent { prefix }` | none of the above | `bare_items`: keywords, snippet templates, user symbols, the stdlib prelude. |
| `InString` | inside an open `"…"` on the line | `[]` (no completion). |
| `InComment` | a `//` line comment before the cursor | `[]` (no completion). |
| `DeclaringName` | whitespace after a keyword that introduces a name | `[]`: the declared name is the author's to choose. |

`detect` checks in this order:

1. string
2. `@`
3. line comment
4. `use`
5. `::`
6. `.`
7. `new`
8. `:`

A partial name after `Namespace::` is `AfterScope` too. The order matters: a string suppresses an `@` inside it, and an `@` tag still completes inside a `///` doc comment.

## Receiver type resolution (AfterDot)

`member_items` needs the type of the receiver expression. It walks the cached HIR with `ExprByEndFinder` and keeps the deepest `HirExpr` whose span ends at `receiver_end`. The expression's `ty` then drives the producer:

| Receiver type | Producer |
|---|---|
| `User(TypeId)` | Dispatch on `hir.types[id]`. `Class` and `Exception` return fields and instance methods, plus inherited members through `base` and each `trait`, walking at most `limits::MAX_INHERITANCE_DEPTH` (64) steps. Static methods are left out: they are reached through `::`. `Struct` returns its fields. `Trait` returns its methods and inherited trait methods. `Enum` returns nothing: variants are reached as `Enum::Variant`, not `e.Variant`. |
| `String` | `axle_hir_core::tables::primitive_methods::STRING_METHODS`, the same table sema dispatches against. |
| `HeapOwned`, `HeapShared`, `Borrow`, `Nullable` | Unwrap and recurse on the inner type. |
| Any receiver a `NUMERIC_METHODS` row names | The table's rows filtered by **exact** receiver equality, so `i32` never offers an `f64` row. |

Built-in properties such as `arr.length` and `string.length` come from `axle_hir_core::tables::builtin_properties`, the table sema resolves member access against.

When the current analysis does not resolve the receiver (typically while the file is mid-edit and does not parse), `member_items` falls back to `member_items_by_name`. It reads the identifier before the `.` from the rope and looks its declared type up by name in the last good analysis, scoped to the function enclosing the cursor first and refused when same-named declarations elsewhere disagree on the type.

Comment suppression asks the lexer (`completion/lexical_state.rs`), so a line inside a multi-line `/* */` block is silent too.

A receiver that is not a plain identifier (a call, an index) yields `[]` rather than a guess.

### Which function a cursor belongs to

The extent of a function and the function around an offset are `axle_hir`'s (`HirFunction::extent`, `HirProgram::user_function_at`). A free function's extent is its declaration through the end of its body. A method's is its body block, because every method carries the span of its whole class and two methods of one class would otherwise tie.

`completion/enclosing.rs` adds only how far those extents can be believed (`ExtentTrust::function_at`). It is read by bare-identifier scope, receiver-by-name and signature help's lexical path. The typo fix of an undefined name reads `user_function_at` directly.

| Analysis | `ExtentTrust` | Cursor outside every extent |
|---|---|---|
| Current report with no lex or parse error | `Exact` | between functions: no function, so no locals or parameters are offered |
| Current report with a lex or parse error, or the last-good snapshot | `Recovered` | the function starting closest before the cursor, because the parser may have cut its body short or the snapshot predates the edit |

The fallback is the exception of an analysis that cannot be believed; on an exact one it would hand the locals of the function above to a cursor between two functions.

`Exact` also requires that the report analysed the text the rope holds now: the lengths match **and** the content is equal (`rope_spells`, chunk by chunk, no copy), because an edit can keep the byte length and still move every extent.

Within the enclosing function, a name resolves to the innermost declaration still in scope at the cursor (`axle_sema_facts::scope::ScopePoint::visible_locals`, held by `code_actions/local_scope.rs` as a set to test a local against).

| Binding | Admitted when |
|---|---|
| a `let` / `var` of a closed block | never, once the block is closed |
| a for-of binding, a C-style `for` initialiser | only while the cursor sits inside the loop body |
| a catch variable | only while the cursor sits inside the catch body |
| a match-arm pattern | only while the cursor sits inside the arm |

The receiver lookup by name (`ReceiverSite::declared_type_of`) and the typo fix of an undefined name read the same scope.

## Import completion (InImport)

Stdlib metadata keys modules with `/` separators (`"std/io"`, `"std/core/bits"`). The source `use` syntax uses `::` (`use std::io::File;`). `import_items` translates between them.

For a typed `segments = ["std", "core"]` (after `use std::core::|`):

1. Walk every module in `stdlib().modules`.
2. A module whose path is exactly `std/core` lists its exports (functions, types, classes) as terminal items.
3. A module whose path starts with `std/core/` contributes its next path segment as a `MODULE` item, deduplicated across siblings.

Leaf exports appear only once at least `SYMBOL_PREFIX_DEPTH = 2` segments are typed. So `use std::|` lists modules only, and `use std::core::|` starts mixing in symbols. `use crate::…::|` lists the local project modules of the document's `axle_project` model.

## Snippets

`bare_items` serves a table of snippet templates, each with tab-stop placeholders (`${1:name}`) and a description. The table covers the common shapes (`main`, `mainv`, `fn`, `class`, `trait`, `let`, `if`, `while`, `for`, `match`, `try`, `throw`, `defer`, `spawn`, `awaitall`, `sync`, `extern`, `struct`, `slit`, and more).

Snippets appear only in `BareIdent` context, so they never pollute member, scoped, import or type positions.

The VS Code extension contributes no snippets of its own. It renders the server's set and filters it client-side on the `axle.completion.snippets` setting. See [`vscode-extension.md`](vscode-extension.md).

## Keyword filtering by context

Each producer returns only what its position can take:

| Context | Keywords returned |
|---|---|
| `BareIdent` | The full keyword list, plus snippets. |
| `AfterDot`, `AfterScope`, `InImport`, `AfterNew` | None. |
| `AfterColon` | Primitives and `void`, under `CompletionItemKind::KEYWORD`, so the editor draws them as keywords. No statement keywords. |

## Ordering

Each item's `sort_text` begins with the digit of its `CompletionRank`. The client sorts lexically, so the lower digit comes first:

| Rank | Digit | Items |
|---|---|---|
| `Local` | 1 | In-scope locals and parameters. |
| `User` | 2 | User functions, types, and stdlib import entries. |
| `Snippet` | 4 | Snippet templates. |
| `Keyword` | 5 | Keywords. |
| `Stdlib` | 7 | The stdlib prelude. |

The discriminants are the single source of this order. A unit test asserts they strictly increase.

## Synthetic symbol filtering

Compiler-synthesised functions (`Class::__ctor`, `Class::__dtor`) never appear in completion lists. The handler filters them with `axle_hir_core::naming::is_synthetic_function`, which tests the terminal suffix.

Mangled class methods (names containing the LLVM separator) are hidden from bare identifier completion. They surface only through `.` completion on a typed receiver. Internal `__`-prefixed FFI symbols are hidden from member completion for the same reason.

## Auto-import on accept

A stdlib type or free function that is neither prelude-visible nor already imported carries an `additionalTextEdits` entry. Accepting it inserts a `use` line at the top of the file. The detail line says `(auto-import)`. The same helper serves bare, type and `new` positions, so every context imports a symbol the same way.

## Lazy documentation

The initial list ships a compact `data` descriptor per stdlib item, not its Markdown. `completionItem/resolve` (`completion::resolve`) re-derives the documentation for the one item the user highlights. A missing or unknown descriptor returns the item unchanged, and a panic in the lookup falls back to the item as received.

## Status

Every context in the table is implemented. Two points constrain them:

- Name-level producers survive a broken edit through `names_analysis`.
- Offset-sensitive producers return `[]` while the file does not compile, as described in [the selectors](#the-analysis-selectors).

## See also

- `crates/6-tools/axle_lsp/src/completion/`: implementation.
- [`semantic-tokens.md`](semantic-tokens.md): sibling handler with the same span-resolution philosophy.
- [`vscode-extension.md`](vscode-extension.md): the client-side snippet filter.
- [`project-model.md`](project-model.md) — where the local modules offered after `use` come from.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Built-in array methods | Not in the member-items producer. Only the built-in properties (`arr.length`) are offered. | `members::items_for_type`, next to the `builtin_properties` call. |
