# Hover — `hover.rs` and `hover/`

**What it is.** The tooltip shown when the cursor rests on a name or an operator. **Why it matters.** Everything it says is what sema decided, so hover cannot disagree with a diagnostic. It is also where an author learns what the source does not mark: that a function waits, or who releases a value. **How to use it.** Read the resolution order, then the parts of a card.

`textDocument/hover` is handled by `hover::hover_at` in `crates/6-tools/axle_lsp/src/hover.rs`. It finds what the cursor is on and builds one `Card` (`hover/card.rs`): a line of code, then sections under rules, the most important first.

| Part | Says | Built by |
|---|---|---|
| code | the signature, the type or the declaration head | `hover/value.rs`, `hover/declaration.rs` |
| documentation | the doc comment of what the cursor names | `hover/declared_doc.rs`, `hover/hover_docs.rs` |
| waiting | whether a call waits, and what a `spawn` keeps | `hover/waiting.rs` |
| memory | who holds the value, and when it is released | `hover/memory.rs` |
| expected parameter | the `name: Type` an argument fills, with its `@param` text | `hover/arguments.rs` |

A section with nothing to say is left out. A literal argument shows only the parameter it fills, and a literal anywhere else has no hover.

## Request flow

```text
textDocument/hover (uri, position)
        │
        ▼
a word of a `use` line? ──► the module or the imported name, done
        │
        ▼
doc.current_analysis()
        └─ none yet ──► doc.before_the_edit(position), and the same steps on it
        │
        ▼
position → byte offset
        │
        ├─ 1. operator under the cursor (??, as, .., >>>) ──► its construct doc
        │
        ├─ 2. smallest expression around the offset
        │        └─ value.rs: operation, call or value ──► card
        │
        ├─ 3. declared name (declaration.rs)
        │        parameter, local, function, type, field, enum variant
        │
        └─ 4. keyword (`own`, `defer`, `fn`) ──► its construct doc
```

The first step with an answer gives it.

1. **Operator.** Punctuation has no useful value hover, and the operands already show their types. The token is found by lexing the document's cached source with the recovering lexer: a word inside a block comment is no keyword.
2. **Expression.** The offset maps to a `HirNodeId` through `SpanIndex::smallest_enclosing`, then to the expression and its function through `goto::find_expr_with_fn`. Statements carry no node id (see [`identifier-spans.md`](identifier-spans.md)).
3. **Declared name.** A binding, a function, a type or a member has no expression node. It is matched against the spans sema stamped on the declarations of the file. A name imported from the stdlib points at its `use` line without being written there, so it never answers for that line.

## On a `use` line

Each word is a place of its own (`session/import_word.rs`), for hover and for go-to-definition alike:

| Word of `use crate::geometry::disc::Disc;` | Hover | Go to |
|---|---|---|
| `geometry`, `disc` | the module the path reaches there, what it offers, and its place from the root of the project | the file, or nothing for a folder |
| `Disc` | its signature and its doc | its declaration, through any `pub use` that hands it on |

Lowering drops `use` declarations, so the statement is read from the text. A path is shown from the root of the project, never as the system spells it (`ModulePlace::shown`).

## An expression whose type is unknown

It has no card. The error is already on screen, and a card that says so teaches nothing.

## While the author types

A re-analysis takes longer than moving the mouse. Until it lands, hover answers from the text that was analysed, through `Document::before_the_edit`: `session/text_change.rs` finds the part the edit replaced, and maps the cursor back. A word the edit touches has no answer, since it may be another name now.

## Type rendering — one SSOT

The hover and signature-help spellings of a type go through `hover/render.rs`, as do the function signatures shared with the outline and completion details.

Completion's pre-sema stdlib surface is spelled by its own `completion/type_ref.rs`, a renderer for the syntactic `HirTypeRef`. It never goes through sema, so it has no resolved type to hand to `axle_hir::pretty`.

The resolved types of hover and signature help go through `hover/render.rs`, which calls `axle_hir::pretty::pretty_type_named`, the renderer sema uses for its error messages. The LSP and the compiler's diagnostics therefore spell `Point*`, `i32[3]` and `null` identically.

`render::param_labels` skips the synthetic `self` receiver that sema stamps at `params[0]` of methods and constructors. The signature labels then match the arguments the user types.

## Documentation block

**A doc belongs to one declaration.** A member that has none shows none: the doc of the class that holds it describes something else.

| The cursor names | Its doc | Function |
|---|---|---|
| a function, a method, a constructor, also from the class name of `new Tank(…)` | the block above its own head | `DocCtx::doc_of_function` |
| a method reached through a trait | the block of the class's method; of the trait's, when the class leaves the default body | `DocCtx::doc_of_contract` |
| a field, a variant | the block above it | `doc_of_field`, `doc_of_variant` |
| a type | the block above its declaration | `doc_of_declared_type` |
| a value | the doc of its type, under the name of that type, so the reader knows what is described | `DocCtx::doc_of_type` |
| a name of the stdlib | the metadata, including the mangled-name match for methods | `DocCtx::stdlib_doc` |

The doc of the project is in `hover/declared_doc.rs`, the one of the stdlib in `hover/hover_docs.rs`. The stdlib is never asked about a name the project declares, so two methods of the same name cannot exchange their docs.

**The head of a method is found in the text.** A `HirFunction` of a method carries the span of the whole class. `navigation/declaration_heads.rs` reads the tokens back from its body to its name, and answers nothing rather than the class. Hover, go-to-definition and the parameter docs all ask it.

A call shows the doc of what it calls, and never the one of the type it returns.

A call to a runtime builtin such as `Console::println` has no stdlib `FunctionId`. Its doc is recovered by the builtin's bare name, so the hover shows `println` with the Console doc.

## A call with no declaration

A vector operation, a word access or a compiler builtin has no parameter names and no doc comment to read. `hover/operations/` describes each one as a declared function would be:

| File | Describes | Recognised by |
|---|---|---|
| `vector.rs` | `i8x16::splat(x)`, `v.sum()` | the call target, over the shape and the lane type of the call |
| `word_access.rs` | `getU64LE(buf, i)` and siblings | the builtin id, read off the word-access table |
| `compiler_call.rs` | the builtins the stdlib is written with | the builtin name |
| `lowered_call.rs` | `getUnchecked(arr, i)`, `a.wrappingAdd(b)`, `Future::all(list)` | the word under the cursor and the node it became |

The last file needs the word because the call is gone: sema turns `getUnchecked` into a plain element read. A test walks the builtin table, so a new builtin without a description fails it.

`text.byteAt(i)` calls a library function that takes the text as its first argument. Hover shows it as it was written, `fn string.byteAt(i: i64) : i32`, and not under the symbol the library links to.

## Waiting

No keyword marks a function that waits. The card of a function, on its declaration and at its calls, says it:

| Fact | Line |
|---|---|
| it waits | **Waits** · calls `read` (line 12). Other tasks run meanwhile. |
| it calls a function value or an imported body | **May wait** |
| neither | nothing |

The absence of a line is not a promise: over a program with errors, a call that did not resolve may hide a wait.

On a `spawn` of a pooled task, the card says whether it keeps a stack while it waits:

| Case | Line |
|---|---|
| the launched function is a native wait with a twin | **No stack** · the task is only a wait |
| it never waits (and the report is clean) | **Runs on a stack** to its end |
| it needs one | **Keeps a stack** while it waits, with the `StackReason` of the frame form |
| it suspends as a machine | **No stack while it waits** |

The facts come from `axle_sema_facts::call::suspending`: `SuspendingFrames` for who waits,
`first_wait` for the first cause in evaluation order. They are derived at the first hover that asks,
and kept with the analysis.

The editor stops before `machine_lowering`, which has the last word on a wait inside a `catch` or a
`match` guard, so the line names that exception. See
[`../concurrency/spawn-backing.md`](../concurrency/spawn-backing.md).

## Memory

For a local or a parameter, `Binding::memory_section` says who holds the value:

| Line | When |
|---|---|
| **Owned** · released at the end of its scope, unless it is given away | the type is `own` |
| **Shared** · released when its last holder lets go | `Shared<T>` |
| **Weak** · does not keep the value alive | `Weak<T>` |
| **Scoped** · released with everything else its scope made | the type is of the arena tier |
| **Borrowed** · its owner releases it | a borrow type |
| **Raw pointer** · nothing tracks it, nothing releases it | `ptr` |
| **Borrowed**, **Borrowed as `mut`**, **Taken with `own`** | how a parameter came in |
| **Reassigned** in this function | the body writes the binding |

A number gets no line about its holder, because nobody releases it. The text uses the words of the language and never those of the backend: whether a binding needs an addressable slot is no use to its author.

The line reads the declared type. It does not say where the value lives, since the escape passes may place an owned object on the stack; it is released at the same point either way.

Tests: `crates/6-tools/axle_lsp/tests/hover_memory.rs`, `hover_waiting.rs` and `hover_operations.rs` beside it.

## See also

- [`doc-comments.md`](doc-comments.md): where the user doc text comes from.
- [`identifier-spans.md`](identifier-spans.md): the span contract that the expression step relies on.
- [`../memory/README.md`](../memory/README.md): the model the memory section summarises.
- [`capabilities.md`](capabilities.md): handler matrix.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Memory section for fields, temporaries and other expressions | Not rendered. `Binding` names a local or a parameter only. | `Binding::read_by` in `crates/6-tools/axle_lsp/src/hover/memory.rs`. |

