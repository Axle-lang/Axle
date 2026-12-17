# Hover — `hover.rs` + `hover/render.rs` + `session/memory.rs`

**What it is.** The tooltip shown when the cursor rests on a name or an operator. **Why it matters.** The type shown is the one sema decided, rendered by one function, so hover cannot disagree with a diagnostic. **How to use it.** Read the resolution order, then the three blocks that make up the payload.

`textDocument/hover` is handled by `hover::hover_at` in `crates/6-tools/axle_lsp/src/hover.rs`. It resolves the cursor in order and assembles one Markdown payload from up to three blocks:

1. the **signature** block: the type or signature, rendered once by `hover/render.rs`;
2. the **documentation** block: the user or stdlib doc comment of what the cursor names, when one exists;
3. the **memory** block: how the compiler treats a local or parameter, when the cursor is on one;
4. the **expected-parameter** block: when the cursor is on a call argument, the callee's `name: Type` for that slot and its `@param` text (`hover/arguments.rs`).

A pure literal argument shows only the expected-parameter block. A pure literal anywhere else, with no memory or doc block, earns no hover.

## Request flow

```text
textDocument/hover (uri, position)
        │
        ▼
doc.current_analysis()            current report only, never last-good
        │
        ▼
position → byte offset
        │
        ├─ 0. operator under cursor?  (??, as, .., >>>, …) ──► construct doc, done
        │
        ├─ 1. span_index.smallest_enclosing(source, offset) → HirNodeId
        │        └─ goto::find_expr_with_fn → HirExpr + enclosing HirFunction
        │             signature block + doc block + memory block (locals/params)
        │
        ├─ 2. no expression → hover_declaration(offset)
        │        ├─ parameter or local declaration span
        │        ├─ type declaration head (class / struct / enum / …)
        │        └─ field or enum-variant name
        │
        └─ 3. nothing above → keyword construct doc (`own`, `defer`, `fn`, …)
        │
        ▼
Hover { contents: Markup(markdown), range: None }
```

## Resolution — expression first, declaration second

1. **Operator under the cursor.** `hover_keyword::resolve` checks whether the cursor sits on an operator token. If so, the operator's construct documentation is the whole answer: punctuation has no useful value hover, and the operands already show their types. The token is found by lexing the document's cached source with the recovering lexer, not the cursor's line alone: a token may span lines, and a word inside a multi-line block comment is no keyword.
2. **Expression under the cursor.** The offset maps to a `HirNodeId` through `SpanIndex::smallest_enclosing`. `goto::find_expr_with_fn` then returns the matching `HirExpr` and its enclosing `HirFunction`.

Only expressions carry node ids; statements do not (see [`identifier-spans.md`](identifier-spans.md)). For a well-formed file the enclosing expression always reaches the cursor.
3. **Declaration.** A binding, a type name or a member name has no expression node, so when step 2 finds nothing, `hover_declaration` matches the offset against the declaration spans sema stamps:
   - a parameter or a local, scoped to its function (this is what makes `let x|` hover work);
   - a type declaration head, which covers the name token even though the stamped span starts at the keyword (so `class Foo` works on `Foo`);
   - a field or enum-variant name, through `hover_member`.

Hover reads only the **current** report, through `Document::current_analysis`. A positional answer computed against last-good bytes would point at the wrong code, so while no current analysis exists the handler returns no result.

## Type rendering — one SSOT

The hover and signature-help spellings of a type go through `hover/render.rs`, as do the function signatures shared with the outline and completion details.

Completion's pre-sema stdlib surface is spelled by its own `completion/type_ref.rs`, a renderer for the syntactic `HirTypeRef`. It never goes through sema, so it has no resolved type to hand to `axle_hir::pretty`.

The resolved types of hover and signature help go through `hover/render.rs`, which calls `axle_hir::pretty::pretty_type_named`, the renderer sema uses for its error messages. The LSP and the compiler's diagnostics therefore spell `Point*`, `i32[3]` and `null` identically.

`render::param_labels` skips the synthetic `self` receiver that sema stamps at `params[0]` of methods and constructors. The signature labels then match the arguments the user types.

## Documentation block

The declaration the cursor refers to is documented from the first source that has text:

| Order | Source | Function |
|---|---|---|
| 1 | Doc comment in the open document, from the cached per-edit scan | `DocCtx::user_doc` (see [`doc-comments.md`](doc-comments.md)) |
| 2 | Stdlib metadata, including the mangled-name match for stdlib methods | `DocCtx::stdlib_doc` |
| 3 | The type the value evaluates to, when it is a user type | `DocCtx::user_type_doc` |
| 4 | The type the value evaluates to, from imported metadata | `DocCtx::type_doc` |

`DocCtx` (`hover/hover_docs.rs`) carries the program, the active document's id and cached source scan, and the unit's source map, so these four, the declaration hovers and the expected-parameter block are its methods rather than free functions repeating the same arguments.

A call to a runtime builtin such as `Console::println` has no stdlib `FunctionId`. Its doc is recovered by the builtin's bare name, so the hover shows `println` with the Console doc.

## Memory-behaviour block — `session/memory.rs`

For a **local** or a **parameter**, `memory::describe` renders a block headed **Memory behaviour**. Every fact is read off sema's stamps. Nothing is re-derived:

| Line | Source | Values |
|---|---|---|
| Ownership | the parameter's `OwnershipKind` (parameters only) | borrowed (`&`), mutable borrow (`mut`), owned (`own`) |
| Storage | the type's storage tier, or the borrow / weak / value shape when the type has no tier | stack, arena, owned heap, shared-refcounted, borrow (`&`), weak reference, value (stack) |
| Mutation | a write-target walk over the enclosing function's body | reassigned, or never reassigned |
| Slot | the `slot_class` stamp | kept in a register (`Direct`), or addressable (`Alloca`) |

The mutation walk does not enter lambda bodies: those live on `HirProgram.lambdas` rather than inline in the function body, so a write made inside a lambda does not count here.

The storage line reads the type. The memory block describes the binding; it does not decide anything for codegen.

Tests: `crates/6-tools/axle_lsp/tests/hover_memory.rs`.

## See also

- [`doc-comments.md`](doc-comments.md): where the user doc text comes from.
- [`identifier-spans.md`](identifier-spans.md): the span contract that the expression step relies on.
- [`../memory/README.md`](../memory/README.md): the model the memory block summarises.
- [`capabilities.md`](capabilities.md): handler matrix.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Memory block for fields, temporaries and other expressions | Not rendered. `memory::describe` returns nothing for any kind other than `Local` and `Param`. | The match in `memory::describe` in `crates/6-tools/axle_lsp/src/session/memory.rs`. |

