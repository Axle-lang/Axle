# LSP — capability matrix

**What it is.** The list of LSP requests the server answers, with the status of each. **Why it matters.** An editor feature either works, works partly, or is absent, and the matrix says which. **How to use it.** Find the method, read its status and notes, then follow the link to the page that owns the handler.

State of every protocol method `axle_lsp` advertises (or could). The
advertised set is declared in one place — `capabilities.rs`
(`server_capabilities()`); `server.rs` routes each request to its serving
module, and `dispatch.rs` carries the re-analysis machinery.
"Implemented" means the feature ships and the handler covers the
common cases listed; "Partial" means the handler ships but caveats
apply; "Planned" means the method will land but has no implementation; "Not planned"
means it has no use case.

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
| `textDocument/didChange` | Implemented (FULL sync) | Sync kind is `TextDocumentSyncKind::FULL`. INCREMENTAL is planned and not wired — the rope is reconstructed from the full text on each change. Lex / parse / sema all run in **recovering** mode, so a mid-edit syntax or type error never blanks navigation, completion or semantic tokens — the recovered (partial) HIR is served while the errors publish separately. See [`README.md`](README.md) §"Pipeline integration". |
| `textDocument/didClose` | Implemented | Drops the document; publishes an empty diagnostics list so stale squiggles disappear. |
| `textDocument/didSave` | Implemented | Advertised via `TextDocumentSyncSaveOptions`; re-analyses the saved document immediately **and refreshes every other open document**, so a saved sibling propagates into cross-file analysis. |
| `textDocument/willSave[WaitUntil]` | Not planned | The formatter runs on demand through `textDocument/formatting`; no pre-save hook is wired. |

## Diagnostics

| Method | Status | Notes |
|---|---|---|
| `textDocument/publishDiagnostics` (push) | Implemented | Lex / parse / sema errors converted via `diagnostics::collect`. Each sema error keeps its `ErrorCode` (encoded via `ErrorCode::stable_id()`), `Span`, message, optional hint, and a machine-readable `SemanticErrorData` payload in `Diagnostic.data` (consumed by `codeAction`). The LSP-computed lints (`axle.unused`, `axle.unused-var` — see [`lints.md`](lints.md)) are appended to the published set. |
| `textDocument/diagnostic` (pull, LSP 3.17) | Implemented | Returns the same lex / parse / sema / lint set the push path publishes, built from the cached analysis as a `FullDocumentDiagnosticReport`. Advertised via `DiagnosticOptions` (no inter-file or workspace pull). |

## Navigation

| Method | Status | Notes |
|---|---|---|
| `textDocument/hover` | Implemented | Expression hover + declaration-identifier hover. Renders the type via the `render::render_type` SSOT, appends the symbol's doc comment (user + stdlib) and, for locals/params, a memory-behaviour block read off sema's stamps. See [`hover.md`](hover.md). |
| `textDocument/definition` | Partial | Locals, parameters, free-function calls, fields, struct literals, scoped paths, casts (`as Type`) and `is` type-checks land. Methods resolve via `HirCallTarget::Method` to the owning class. Type targets land on the declaration head via `HirProgram::type_def_span` (so member-less types are reachable too). **Cross-file** targets resolve: the target URI comes from the span's source in the project-unit source map. Lambda captures are not covered. |
| `textDocument/declaration` | Implemented | Aliased to `definition` — Axle has no header/impl split, so a declaration and a definition are the same site. |
| `textDocument/typeDefinition` | Implemented (`type_nav.rs`) | Expression / binding under the cursor → its type's declaration head (`type_def_span`). |
| `textDocument/implementation` | Implemented (`type_nav.rs`) | `trait I` → its implementing classes. |
| `textDocument/references` | Partial | Locals, parameters, free functions, and **user types** (class / struct / trait / enum — the declaration head plus every `new T()` / `T { … }` / `x as T` / `x is T` / `T::Variant` / `: T` occurrence, collected by `type_refs.rs`), **across project files** (each result's URI resolves from its span's source). Methods and fields are not covered. |
| `textDocument/documentHighlight` | Implemented (`highlight.rs`) | Single-file occurrences of the binding under the cursor. A local / parameter binding is reported `WRITE`, its uses `READ`; a function header is `TEXT`. (Bare-local assignment writes can't be split out — `HirLValue` carries no source span — so they read as `READ`.) |

## Symbols + outline

| Method | Status | Notes |
|---|---|---|
| `textDocument/documentSymbol` | Implemented | Classes / structs / enums / traits nest their children. The type's range + selection range come from `HirProgram::type_def_span` (the declaration head), so **member-less types appear in the outline too**; each child uses its own span. Alias types are omitted from the outline. Generic instantiations (the records the compiler makes per argument list) are skipped, and a function appears once even though its instances share its span. |
| `workspace/symbol` | Partial | Case-insensitive substring match, capped at 200 results. Because each document is analysed as its whole project unit, results span the project's files once any of them is open. Files belonging to no open project are not indexed (needs a persistent index). Generic instantiations are skipped, and a function is listed once per name and place. |

## Editing

| Method | Status | Notes |
|---|---|---|
| `textDocument/completion` | Implemented (context-aware) | 9 contexts: AfterDot, AfterScope, InImport, AfterColon, AfterNew, BareIdent, AfterAt (a doc-comment tag, or a declaration annotation from the document's own vocabulary), InString, InComment. See [`completion.md`](completion.md). |
| `completionItem/resolve` | Implemented | Advertised (`resolve_provider: true`). The initial list ships a compact `data` descriptor per item; the stdlib doc text is fetched lazily in `resolve` so a large prelude doesn't pay the doc-render cost up front. |
| `textDocument/signatureHelp` | Implemented | Locates the enclosing call (receiver-offset aware for method calls) and renders its signature via the shared `render::param_labels`. `active_parameter` counts the top-level commas in the rope between `(` and the cursor. |
| `textDocument/codeAction` | Partial | Quick-fixes: `E0002` (undefined variable) "did you mean" via Levenshtein over in-scope symbols, stdlib auto-import (`use std::…` insertion), the drop-the-`mut` edit for the unused-`mut` lint, the `_`-prefix and remove-declaration edits for the unused-binding lint (`code_actions/unused.rs`), and generative actions offered from the cursor rather than from a diagnostic (`code_actions_gen.rs`): fill a call's missing arguments, generate a constructor for a class or struct with fields and no constructor, and stub a trait's missing methods. The offending name is read from the diagnostic's structured `SemanticErrorData` payload, falling back to parsing the message text. Other codes (`E0014` undefined type, `E0015` method not found, `E0016` field not found) have no fix. Reads `Document::name_analyses()` — the current analysis, then the last good one — so fixes stay live mid-edit. |
| `codeAction/resolve` | Not planned | Actions ship fully resolved. |
| `textDocument/rename` | Partial | Locals, parameters, free functions, and **user types** (class / struct / trait / enum — the rename rewrites the declaration head and every `new T()` / `T { … }` / `x as T` / `x is T` / `T::Variant` / `: T` use, with the synthetic `T::__ctor` key remapped); the `WorkspaceEdit` groups edits **per URI**, so a project-wide rename touches every file that references the symbol. Methods and fields are refused with a structured error. |
| `textDocument/prepareRename` | Implemented | `rename::prepare` returns `RangeWithPlaceholder` from `word_at_offset` over the rope, so the client validates the target before prompting. |
| `textDocument/formatting` | Implemented | Full-document formatting via `axle_fmt` (`requests::on_formatting`), configured from the project's `axle.toml` `[fmt]` section (`server::fmt_config_for`). |
| `textDocument/rangeFormatting` / `onTypeFormatting` | Not planned | The formatter reflows whole declarations; partial-range / on-type formatting isn't wired. |

## Highlighting + hints

| Method | Status | Notes |
|---|---|---|
| `textDocument/semanticTokens/full` | Implemented | 21 token types + 10 modifiers (see [`semantic-tokens.md`](semantic-tokens.md)), from the HIR plus a lexical layer for keywords, primitive types, annotations and type names in type position. Per-identifier scoping via `HirCallExpr.callee_span` / `HirStructInit.name_span`. Token columns + lengths go through `SourceMap::span_to_lsp_range` (UTF-16 code units), so a multi-byte character before a token doesn't shift it. |
| `textDocument/semanticTokens/full/delta` | Planned | Always sends the full token vector. |
| `textDocument/semanticTokens/range` | Implemented | `range: Some(true)`; `semantic_tokens::tokens_in_range` shares the full walk + UTF-16 encoding, filtering to the requested line window. |
| `textDocument/inlayHint` | Implemented | Inferred type annotations on `let` and on lambda parameters, and parameter-name hints at call sites (the callee's parameter names labelled against each argument, receiver-offset aware for method calls; constructor / trait / builtin / vector / lambda / import targets are left alone since they carry ambiguous indices or no single resolvable callee). Gated client-side behind `axle.inlayHints.*`. Lambda return-type hints are planned. |
| `inlayHint/resolve` | Not planned | Hints ship fully populated. |

## Hierarchy

| Method | Status | Notes |
|---|---|---|
| `textDocument/prepareCallHierarchy` + `callHierarchy/{incoming,outgoing}` | Implemented (`call_hierarchy.rs`) | `prepare` resolves the cursor to the call under it (or the enclosing function); `incoming` / `outgoing` walk the project-unit HIR for referenceable `Function` call edges. The `FunctionId` is stashed in the item's `data`. Synthetic ctor/dtor functions are filtered out. |
| `textDocument/prepareTypeHierarchy` + `typeHierarchy/{subtypes,supertypes}` | Implemented (`type_hierarchy.rs`) | Advertised by dynamic registration in `initialized` (lsp-types 0.94 has no typed capability field). `prepare` resolves the cursor to a type and stashes its `TypeId` in `data`; *supertypes* reads a class's base + implemented traits (or a trait's parent traits); *subtypes* reuses `type_nav::implementors` — every class/trait that names the target as a supertype. |

## Folding + selection

| Method | Status | Notes |
|---|---|---|
| `textDocument/foldingRange` | Implemented (`folding.rs`) | Function bodies, type declarations, multi-line blocks. |
| `textDocument/selectionRange` | Implemented (`selection.rs`) | Smart-expand through the enclosing HIR spans. |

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
| `textDocument/documentLink` | Implemented (`document_link.rs`) | Advertised with `resolve_provider: false` (links ship fully resolved). |
| `textDocument/codeLens` | Implemented (`code_lens.rs`) | An "N references" lens above every user function and an "N implementors" lens above every user class / trait. A generic instantiation gets no lens; its methods share the template's lens. The initial pass emits only ranges + a `data` tag; the count is computed lazily in `codeLens/resolve` (`resolve_provider: true`), so the O(uses) walk runs once per *visible* lens. |
| `textDocument/moniker` | Not planned | Out of scope. |
| `textDocument/inlineValue` | Not planned | Debugger scope. |

## See also

- [`README.md`](README.md) — LSP architecture overview
- [`semantic-tokens.md`](semantic-tokens.md) — token type catalogue
- [`completion.md`](completion.md) — context detection details
- `crates/6-tools/axle_lsp/README.md` — module map

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Incremental text sync | Not wired. Every change sends the full text and the rope is rebuilt from it. | `document.rs` and the sync handler in `server.rs`. |
| `textDocument/semanticTokens/full/delta` | Planned. Every request returns the full token vector. | `semantic_tokens/` next to the full walk. |
| Lambda return-type inlay hints | Planned. | `inlay_hints/`. |
| `workspace/symbol` over files outside any open project | Not indexed; needs a persistent index. | `workspace_symbols.rs` and the project model in `axle_project`. |
| `$/cancelRequest` stopping in-flight work | Not checked by handlers: none runs long pure-Rust work today. | The request handlers in `requests.rs` and `requests_nav.rs`, if a long handler is added. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Rename: "Methods and fields are refused with a structured error." | Methods and fields are resolved and renamed; only stdlib- or generated-origin targets are refused. | wrong | `crates/6-tools/axle_lsp/src/rename.rs` (`refuse_if_synthetic`) |
| References: "Methods and fields are not covered." | Method and field occurrences are collected. | wrong | `crates/6-tools/axle_lsp/src/references.rs` (`RefTarget::Method`, `RefTarget::Field`) |
| Parameter-name hints: trait targets are "left alone". | Trait-method call arguments are labelled from the trait contract. | wrong | `crates/6-tools/axle_lsp/src/inlay_hints.rs` (`collect_trait_method_param_hints`) |

