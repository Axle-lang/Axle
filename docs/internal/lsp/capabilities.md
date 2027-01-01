# LSP — capability matrix

**What it is.** The list of LSP requests the server answers, with the status of each. **Why it matters.** An editor feature either works, works partly, or is absent, and the matrix says which. **How to use it.** Find the method, read its status and notes, then follow the link to the page that owns the handler.

State of every protocol method `axle_lsp` advertises (or could). The advertised set is declared in one place — `server/capabilities.rs` (`server_capabilities()`). `server/server.rs` routes each request to its serving module, and `server/dispatch.rs` carries the re-analysis machinery.

| Status | Meaning |
|---|---|
| Implemented | The feature ships and the handler covers the common cases listed |
| Partial | The handler ships, but caveats apply |
| Planned | The method will land but has no implementation |
| Not planned | The method has no use case |

## Lifecycle

| Method | Status | Notes |
|---|---|---|
| `initialize` / `initialized` | Implemented | Advertises every capability listed below. Server name + version reported via `serverInfo`. |
| `shutdown` / `exit` | Implemented | Delegates to tower-lsp. |
| `$/cancelRequest` | Partial | tower-lsp processes the message; in-flight handlers don't check cancellation tokens (no handler runs long-running pure-Rust work). |

## Text synchronisation

| Method | Status | Notes |
|---|---|---|
| `textDocument/didOpen` | Implemented | Inserts the document, kicks off the initial analyse, publishes diagnostics. |
| `textDocument/didChange` | Implemented (FULL sync) | See [below](#textdocumentdidchange-notes) |
| `textDocument/didClose` | Implemented | Drops the document; publishes an empty diagnostics list so stale squiggles disappear. |
| `textDocument/didSave` | Implemented | Advertised via `TextDocumentSyncSaveOptions`; re-analyses the saved document immediately **and refreshes every other open document**, so a saved sibling propagates into cross-file analysis. |
| `textDocument/willSave[WaitUntil]` | Not planned | The formatter runs on demand through `textDocument/formatting`; no pre-save hook is wired. |

### `textDocument/didChange` notes

- Sync kind is `TextDocumentSyncKind::FULL`. INCREMENTAL is planned and not wired — the rope is reconstructed from the full text on each change.
- Lex / parse / sema all run in **recovering** mode, so a mid-edit syntax or type error never blanks navigation, completion or semantic tokens — the recovered (partial) HIR is served while the errors publish separately.
- See [`README.md`](README.md) §"Pipeline integration".

## Diagnostics

| Method | Status | Notes |
|---|---|---|
| `textDocument/publishDiagnostics` (push) | Implemented | See [below](#textdocumentpublishdiagnostics-push-notes) |
| `textDocument/diagnostic` (pull, LSP 3.17) | Implemented | Returns the same lex / parse / sema / lint set the push path publishes, built from the cached analysis as a `FullDocumentDiagnosticReport`. Advertised via `DiagnosticOptions` (no inter-file or workspace pull). |

### `textDocument/publishDiagnostics` (push) notes

- Lex / parse / sema errors converted via `diagnostics::collect_for_source`.
- An import that leads nowhere is reported once, on its line, with the module or the package that is missing. The errors on the name it should have brought are left out, see [`project-model.md`](project-model.md#an-import-that-leads-nowhere).
- Each sema error keeps its `ErrorCode` (encoded via `ErrorCode::stable_id()`), `Span`, message, optional hint, and a machine-readable `SemanticErrorData` payload in `Diagnostic.data` (consumed by `codeAction`).
- The LSP-computed lints (`axle.unused`, `axle.unused-var` — see [`lints.md`](lints.md)) are appended to the published set.

## Navigation

| Method | Status | Notes |
|---|---|---|
| `textDocument/hover` | Implemented | See [below](#textdocumenthover-notes) |
| `textDocument/definition` | Partial | See [below](#textdocumentdefinition-notes) |
| `textDocument/declaration` | Implemented | Aliased to `definition` — Axle has no header/impl split, so a declaration and a definition are the same site. |
| `textDocument/typeDefinition` | Implemented (`navigation/type_nav.rs`) | Expression / binding under the cursor → its type's declaration head (`type_def_span`). |
| `textDocument/implementation` | Implemented (`navigation/type_nav.rs`) | `trait I` → its implementing classes, structs and enums (`:` lists included). A generic instantiation is not listed: its template already is, so one declaration site counts once (code lens and subtypes read the same relation). |
| `textDocument/references` | Partial | See [below](#textdocumentreferences-notes) |
| `textDocument/documentHighlight` | Implemented (`navigation/highlight.rs`) | See [below](#textdocumentdocumenthighlight-notes) |

### `textDocument/hover` notes

- Expression hover + declaration-identifier hover.
- Renders the type via the `render::render_type` SSOT, appends the symbol's doc comment (user + stdlib), whether a call waits, whether a `spawn` keeps a stack, and who holds a local or a parameter.
- Vector operations, word accesses and compiler builtins have a signature and a description of their own. See [`hover.md`](hover.md).

### `textDocument/definition` notes

- Locals, parameters, free-function calls, fields, struct literals, scoped paths, casts (`as Type`) and `is` type-checks land.
- Methods resolve via `HirCallTarget::Method` to the owning class.
- Type targets land on the declaration head via `HirProgram::type_def_span` (so member-less types are reachable too).
- **Cross-file** targets resolve: the target URI comes from the span's source in the project-unit source map. Lambda captures are not covered.

### `textDocument/references` notes

- Locals, parameters, functions, methods, fields, and **user types** (class / struct / trait / enum — the declaration head plus every `new T()` / `T { … }` / `x as T` / `x is T` / `T::Variant` / `: T` occurrence, collected by `type_refs.rs`), **across project files** (each result's URI resolves from its span's source).
- Uses reached: calls, a function used as a value, a struct-literal field label, and a binding captured by a lambda (read back through the closure's capture list).
- A call through a trait-typed receiver resolves to the trait, not the method.

### `textDocument/documentHighlight` notes

- Single-file occurrences of the binding under the cursor. A local / parameter binding is reported `WRITE`, its uses `READ`; a function header is `TEXT`.
- (Bare-local assignment writes can't be split out — `HirLValue` carries no source span — so they read as `READ`.)

## Symbols + outline

| Method | Status | Notes |
|---|---|---|
| `textDocument/documentSymbol` | Implemented | See [below](#textdocumentdocumentsymbol-notes) |
| `workspace/symbol` | Partial | See [below](#workspacesymbol-notes) |

### `textDocument/documentSymbol` notes

- Classes / structs / enums / traits nest their children.
- The type's range + selection range come from `HirProgram::type_def_span` (the declaration head), so **member-less types appear in the outline too**; each child uses its own span.
- Alias types are omitted from the outline.
- Generic instantiations (the records the compiler makes per argument list) are skipped, and a function appears once even though its instances share its span.

### `workspace/symbol` notes

- Case-insensitive substring match, capped at 200 results.
- Because each document is analysed as its whole project unit, results span the project's files once any of them is open; a symbol is listed once however many open documents of the unit carry it (the dedup spans the whole search, keyed on name and declaration site).
- Files belonging to no open project are not indexed (needs a persistent index).
- Generic instantiations are skipped, and a function is listed once per name and place.

## Editing

| Method | Status | Notes |
|---|---|---|
| `textDocument/completion` | Implemented (context-aware) | See [below](#textdocumentcompletion-notes) |
| `completionItem/resolve` | Implemented | Advertised (`resolve_provider: true`). The initial list ships a compact `data` descriptor per item; the stdlib doc text is fetched lazily in `resolve` so a large prelude doesn't pay the doc-render cost up front. |
| `textDocument/signatureHelp` | Implemented | See [below](#textdocumentsignaturehelp-notes) |
| `textDocument/codeAction` | Partial | See [below](#textdocumentcodeaction-notes) |
| `codeAction/resolve` | Not planned | Actions ship fully resolved. |
| `textDocument/rename` | Partial | See [below](#textdocumentrename-notes) |
| `textDocument/prepareRename` | Implemented | `rename::prepare` returns `RangeWithPlaceholder` for the identifier token under the cursor (`navigation/identifier_at.rs`), so the client validates the target before prompting; a comment, a string or a keyword offers nothing. |
| `textDocument/formatting` | Implemented | See [below](#textdocumentformatting-notes) |
| `textDocument/rangeFormatting` | Implemented | See [below](#textdocumentrangeformatting-notes) |
| `textDocument/onTypeFormatting` | Not planned | While a block is being typed the file does not parse, and the formatter declines unparsable input. |

### `textDocument/completion` notes

- 10 contexts: AfterDot, AfterScope, InImport, AfterColon, AfterNew, BareIdent, AfterAt (a doc-comment tag, or a declaration annotation from the document's own vocabulary), InString, InComment, DeclaringName.
- See [`completion.md`](completion.md).

### `textDocument/signatureHelp` notes

- Triggered on `(` and `,`; a `,` re-triggers so the highlighted parameter follows the cursor.
- Locates the enclosing call (receiver-offset aware for method calls) and renders its signature via the shared `render::param_labels`.
- Hover and signature help share one `UserArgIndex` door that skips the method receiver at `args[0]`.
- `active_parameter` counts top-level comma tokens between the call's own `(` and the cursor. They are lexer tokens, so commas in strings, comments and nested calls do not count.

A type-argument list such as `g<A, B>(x)` is skipped whole:

| Question | Rule |
|---|---|
| what opens it | an identifier followed by a `<` that a balanced closer closes over type-shaped tokens only |
| what may follow the closer | `(`, `)`, `,`, `::`, `{` or `[`, so `a < b, c > d` stays two comparisons |
| `>>` and `>>>` | close two and three levels; one reaching past the list's depth is a shift |

### `textDocument/codeAction` notes

| Trigger | Action | Module |
|---|---|---|
| `E0002` | "did you mean", by Levenshtein over in-scope names; a local counts only while its block is still open at the diagnostic (`code_actions/local_scope.rs`) | `code_actions/undefined_name.rs` |
| `E0002` | stdlib auto-import (`use std::…` insertion) | `code_actions/undefined_name.rs` |
| lint `axle.unused-var` | turn the `var` into `let` | `code_actions/var_let.rs` |
| lint `axle.unused` | prefix with `_`, or remove the declaration | `code_actions/unused.rs` |
| the cursor | fill a call's missing arguments | `code_actions/generate.rs` |
| the cursor | generate a constructor for a class with fields and none | `code_actions/generate.rs` |
| the cursor | stub a trait's missing methods | `code_actions/generate.rs` |

- The offending name is read from the diagnostic's structured `SemanticErrorData` payload, falling back to parsing the message text.
- Other codes (`E0014` undefined type, `E0015` method not found, `E0016` field not found) have no fix.
- Reads `Document::name_analyses()` (the current analysis, then the last good one), so fixes stay live mid-edit.

### `textDocument/rename` notes

- Locals, parameters, free functions, and **user types** (class / struct / trait / enum — the rename rewrites the declaration head and every `new T()` / `T { … }` / `x as T` / `x is T` / `T::Variant` / `: T` use, with the synthetic `T::__ctor` key remapped); the `WorkspaceEdit` groups edits **per URI**, so a project-wide rename touches every file that references the symbol.
- Methods and fields are renamed too; only stdlib- or generated-origin targets are refused. See [Rename guards](#rename-guards).

### `textDocument/formatting` notes

- `formatting/` runs `axle_fmt` on a blocking thread over a snapshot and answers with **minimal edits** (one per changed hunk, via `axle_fmt::line_diff`), never a whole-document replace.
- Config comes from the project's `axle.toml` `[fmt]` section; a buffer with no file behind it takes the defaults plus the client's `tab_size` / `insert_spaces`.
- A refusal (unparsable buffer, unreadable `[fmt]` table) is an error response (`RequestFailed`) the client shows; an edit that lands during the format fails the request with `ContentModified`.

### `textDocument/rangeFormatting` notes

- The same engine; the answer keeps the hunks that belong to the range, whole (a hunk can extend past the range, e.g. a reordered `use` block).
- A hunk that replaces text belongs when its bytes overlap the range, both ends half-open: a hunk ending where the range starts is the previous line's, and a caret holds only the hunk whose bytes contain it.
- A pure insertion belongs anywhere in the range, ends included. A range outside the document is refused.

## Highlighting + hints

| Method | Status | Notes |
|---|---|---|
| `textDocument/semanticTokens/full` | Implemented | See [below](#textdocumentsemantictokensfull-notes) |
| `textDocument/semanticTokens/full/delta` | Planned | Always sends the full token vector. |
| `textDocument/semanticTokens/range` | Implemented | `range: Some(true)`; `semantic_tokens::tokens_in_range` paints as the full request does, and keeps the requested lines. |
| `textDocument/inlayHint` | Implemented | See [below](#textdocumentinlayhint-notes) |
| `inlayHint/resolve` | Not planned | Hints ship fully populated. |

### `textDocument/semanticTokens/full` notes

- 21 token types + 11 modifiers (see [`semantic-tokens.md`](semantic-tokens.md)), one per word, from the place the word stands in.
- Answered before the first analysis: the program only refines the kind of a name declared elsewhere.
- Columns and lengths count UTF-16 code units, so a multi-byte character before a token does not shift it.

### `textDocument/inlayHint` notes

- Inferred type annotations on `let` and on lambda parameters, and parameter-name hints at call sites (the callee's parameter names labelled against each argument, receiver-offset aware for method calls, a trait-method call labelled from the trait contract; constructor / builtin / vector / lambda / import targets are left alone since they carry ambiguous indices or no single resolvable callee).
- No parameter name in front of an argument that already ends on it (`draw(level)`, `draw(self.level)`), and no type for a name whose type did not resolve.
- The receiver is counted once, in `CallArguments` (`signature_help/call_site.rs`): a static method has none, so its labels start at its first parameter.
- Gated client-side behind `axle.inlayHints.*`. Lambda return-type hints are planned.

## Hierarchy

| Method | Status | Notes |
|---|---|---|
| `textDocument/prepareCallHierarchy` + `callHierarchy/{incoming,outgoing}` | Implemented (`navigation/call_hierarchy.rs`) | See [below](#textdocumentpreparecallhierarchy--callhierarchyincomingoutgoing-notes) |
| `textDocument/prepareTypeHierarchy` + `typeHierarchy/{subtypes,supertypes}` | Implemented (`navigation/type_hierarchy.rs`) | See [below](#textdocumentpreparetypehierarchy--typehierarchysubtypessupertypes-notes) |

### `textDocument/prepareCallHierarchy` + `callHierarchy/{incoming,outgoing}` notes

- `prepare` resolves the cursor to the call under it (or the enclosing function: `HirProgram::user_function_at`, the narrowest user function whose extent holds the cursor); `incoming` / `outgoing` walk the project-unit HIR for referenceable `Function` call edges.
- The `FunctionId` is stashed in the item's `data`. Synthetic ctor/dtor functions are filtered out.

### `textDocument/prepareTypeHierarchy` + `typeHierarchy/{subtypes,supertypes}` notes

- Advertised by dynamic registration in `initialized` (lsp-types 0.94 has no typed capability field).
- `prepare` resolves the cursor to a type and stashes its `TypeId` in `data`; *supertypes* reads a class's base + implemented traits (or a trait's parent traits); *subtypes* reuses `type_nav::declarers` — every class/trait that names the target as a supertype.

## Folding + selection

| Method | Status | Notes |
|---|---|---|
| `textDocument/foldingRange` | Implemented (`outline/folding.rs`) | Function bodies, type declarations, multi-line blocks. |
| `textDocument/selectionRange` | Implemented (`outline/selection.rs`) | Smart-expand through the enclosing HIR spans. |

## Workspace

| Method | Status | Notes |
|---|---|---|
| `workspace/didChangeConfiguration` | Not planned | Client-side settings (`axle.inlayHints.*`, `axle.completion.snippets`, …) are applied through VS Code middleware filters; the server has no settings to receive. |
| `workspace/didChangeWatchedFiles` | Implemented | Registered dynamically in `initialized` for `**/*.axle`. On an external change the server re-analyses every open document so cross-file resolution stays current (same refresh as `didSave`). |
| `workspace/configuration` | Not planned | Same rationale as `didChangeConfiguration`. |
| `workspace/executeCommand` | Not planned | No custom commands. |
| `workspace/applyEdit` | Not planned (server side) | Server doesn't initiate edits — `rename` returns a `WorkspaceEdit` and the client applies it. |

## Misc

| Method | Status | Notes |
|---|---|---|
| `textDocument/linkedEditingRange` | Not planned | Low priority. |
| `textDocument/documentLink` | Not planned | An editor underlines a link at all times. Each word of a `use` path answers `definition` instead, which underlines the word under the pointer alone. |
| `textDocument/codeLens` | Implemented (`outline/code_lens.rs`) | See [below](#textdocumentcodelens-notes) |
| `textDocument/moniker` | Not planned | Out of scope. |
| `textDocument/inlineValue` | Not planned | Debugger scope. |

### `textDocument/codeLens` notes

- An "N references" lens above every user function and an "N declarers" lens above every user class / trait.
- A generic declaration carries one lens, which counts the uses of every instance. An imported name gets none on its `use` line.
- The initial pass emits only ranges + a `data` tag; the count is given by `codeLens/resolve` (`resolve_provider: true`).
- The first count walks the program once and keeps every call site (`navigation/call_sites.rs`), so the others are a lookup. The records of a generic declaration and the declarers of a type are filed once too (`navigation/declaration_index.rs`): the lenses of a file cost what the file holds, and not its size times the size of the program.

## See also

- [`README.md`](README.md) — LSP architecture overview
- [`semantic-tokens.md`](semantic-tokens.md) — token type catalogue
- [`completion.md`](completion.md) — context detection details
- `crates/6-tools/axle_lsp/README.md` — module map
- [`project-model.md`](project-model.md) — how the server finds the files of a multi-file project.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Incremental text sync | Not wired. Every change sends the full text and the rope is rebuilt from it. | `session/document.rs` and the sync handler in `server/server.rs`. |
| `textDocument/semanticTokens/full/delta` | Planned. Every request returns the full token vector. | `semantic_tokens/` next to the full walk. |
| Lambda return-type inlay hints | Planned. | `inlay_hints/`. |
| `workspace/symbol` over files outside any open project | Not indexed; needs a persistent index. | `outline/workspace_symbols.rs` and the project model in `axle_project`. |
| `$/cancelRequest` stopping in-flight work | Not checked by handlers: none runs long pure-Rust work today. | The request handlers in `server/requests.rs` and `server/requests_nav.rs`, if a long handler is added. |

## Rename guards

A rename is refused, as a structured `InvalidParams` error, rather than applied wrongly. The new name is checked first, then the target passes the remaining doors:

| Door | Refuses when |
|---|---|
| `navigation/rename.rs` (`rename`) | the new name is not an Axle identifier, or is a reserved keyword |
| `navigation/identifier_at.rs` (`IdentifierAt::locate`) | the cursor is not on an identifier token: inside a comment, a string or number literal, a keyword, an operator. The HIR span index only knows the enclosing *expression*, so it cannot tell. |
| `Analysis::renameable_target` (`navigation/rename.rs`) | the symbol the cursor's node resolves to is not spelled as the identifier under the cursor (a label inside a struct literal, a trait-dispatched call). A type is otherwise recognised by name. |
| `RefTarget::collides_with` | the new name is already held in the symbol's scope: another local or parameter of the function, or a global or free function of the program that a local or parameter would then capture, another method or field of the type, a method of any class on the method's inheritance line (the renamed method would become its override), a global or another free function for a free function, another type of the program. |
| `RefTarget::is_override_family_member` | the method shares its name with a method of an ancestor or a descendant class. Sema pairs an override with the method it shadows by name, and the collector finds only the exact `(class, method)` occurrences, so renaming one half would silently end the override. The whole family is not renamed: the request is refused. |
| `rename_plan::EditPlan` | any edited range's text differs from the old name, or has no editor position. One bad range refuses the whole rename; nothing is half-applied. A symbol whose declaration identifier cannot be located is refused for the same reason. |

A shorthand struct initialiser (`Vec3 { x, y }`) writes the field label and the value binding as one
token, so both the field and the local resolve to the same span.

`EditPlan` is told which spans are such tokens (`UnitView::shorthand_init_spans`
(`navigation/reference_collector.rs`)) and splits them: renaming the field `x` to `px` writes
`px: x`, renaming the local `x` to `px` writes `x: px`.

A span counts as shorthand only when it is a lone identifier spelled as the declared field and its
value is no field read, which rules out the copy sema synthesises for a struct assignment.

Declaration names carry no span of their own, so they are recovered from a bounded re-lex (`navigation/name_window.rs`, recovering lexer, window ends moved to character boundaries). A recovery that fails yields no declaration, never the enclosing statement or class.

## Line model

An editor ends a line at `\n`, `\r\n` or a lone `\r`. The rope's own line methods also break at
U+000B, U+000C, U+0085, U+2028 and U+2029 (ropey's default `unicode_lines`), which would put every
position after such a character one line off for the client.

Every line number that crosses the wire therefore goes through `session/conversions.rs` (`LspLines`,
`lsp_line_texts`, `position_to_offset`), which counts the protocol's terminators only; the rope's
line methods are not used for a position.


