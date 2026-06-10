# LSP — capability matrix

State of every protocol method `axle_lsp` advertises (or could). The
advertised set is declared in one place — `capabilities.rs`
(`server_capabilities()`); `dispatch.rs` routes each request to its
serving module.
"Implemented" means the feature ships and the handler covers the
common cases listed; "Partial" means the handler ships but caveats
apply; "Planned" means the method will land but has no implementation today; "Not planned"
means we have no use case today.

## Lifecycle

| Method | Status | Notes |
|---|---|---|
| `initialize` / `initialized` | Implemented | Advertises every capability listed below. Server name + version reported via `serverInfo`. |
| `shutdown` / `exit` | Implemented | Delegates to tower-lsp. |
| `$/cancelRequest` | Partial | tower-lsp processes the message; in-flight handlers don't check cancellation tokens (no long-running pure-Rust work today). |

## Text synchronisation

| Method | Status | Notes |
|---|---|---|
| `textDocument/didOpen` | Implemented | Inserts the document, kicks off the initial analyse, publishes diagnostics. |
| `textDocument/didChange` | Implemented (FULL sync) | Sync kind is `TextDocumentSyncKind::FULL`. INCREMENTAL is planned but not yet wired — the rope is reconstructed from the full text on each change. |
| `textDocument/didClose` | Implemented | Drops the document; publishes an empty diagnostics list so stale squiggles disappear. |
| `textDocument/didSave` | Implemented | Advertised via `TextDocumentSyncSaveOptions`; re-analyses the saved document immediately **and refreshes every other open document**, so a saved sibling propagates into cross-file analysis. |
| `textDocument/willSave[WaitUntil]` | Not planned | Requires a formatter. |

## Diagnostics

| Method | Status | Notes |
|---|---|---|
| `textDocument/publishDiagnostics` (push) | Implemented | Lex / parse / sema errors converted via `diagnostics::collect`. Each sema error keeps its `ErrorCode`, `Span`, message, optional hint. The LSP-computed lints (`axle.unused`, `axle.prefer-const` — see [`lints.md`](lints.md)) are appended to the published set. |
| `textDocument/diagnostic` (pull, LSP 3.17) | Not planned | Push model covers the use case. |

## Navigation

| Method | Status | Notes |
|---|---|---|
| `textDocument/hover` | Implemented | Expression hover + declaration-identifier hover. Renders the type via the `render::render_type` SSOT, appends the symbol's doc comment (user + stdlib) and, for locals/params, a memory-behaviour block read off sema's stamps. See [`hover.md`](hover.md). |
| `textDocument/definition` | Partial | Locals, parameters, free-function calls, fields, struct literals, scoped paths, casts (`as Type`) and `is` type-checks land. Methods resolve via `HirCallTarget::Method` to the owning class. Type targets land on the declaration head via `HirProgram::type_def_span` (so member-less types are reachable too). **Cross-file** targets resolve: the target URI comes from the span's source in the project-unit source map. Lambda captures are not yet covered. |
| `textDocument/declaration` | Not planned | Redundant with `definition` until we ship separate decl/def files. |
| `textDocument/typeDefinition` | Implemented (`type_nav.rs`) | Expression / binding under the cursor → its type's declaration head (`type_def_span`). |
| `textDocument/implementation` | Implemented (`type_nav.rs`) | `interface I` → its implementing classes. |
| `textDocument/references` | Partial | Locals, parameters, free functions, **across project files** (each result's URI resolves from its span's source). Methods, fields, types not yet covered. |
| `textDocument/documentHighlight` | Implemented (`highlight.rs`) | Single-file occurrences of the binding under the cursor. |

## Symbols + outline

| Method | Status | Notes |
|---|---|---|
| `textDocument/documentSymbol` | Implemented | Classes / structs / enums / interfaces nest their children. The type's range + selection range come from `HirProgram::type_def_span` (the declaration head), so **member-less types appear in the outline too**; each child uses its own span. Alias types are omitted from the outline. |
| `workspace/symbol` | Partial | Substring-match (lowercase). Because each document is analysed as its whole project unit, results span the project's files once any of them is open. Files belonging to no open project are not indexed (needs a persistent index). |

## Editing

| Method | Status | Notes |
|---|---|---|
| `textDocument/completion` | Implemented (context-aware) | 8 contexts: AfterDot, AfterScope, InImport, AfterColon, AfterNew, BareIdent, InString, InComment. See [`completion.md`](completion.md). |
| `completionItem/resolve` | Not planned | Items are already fully populated when sent. |
| `textDocument/signatureHelp` | Implemented | Locates the enclosing call (receiver-offset aware for method calls) and renders its signature via the shared `render::param_labels`. `active_parameter` counts the top-level commas in the rope between `(` and the cursor. |
| `textDocument/codeAction` | Partial | Quick-fixes: `E0002` (undefined variable) "did you mean" via Levenshtein over in-scope symbols, stdlib auto-import (`use std::…` insertion), and the `let` → `const` edit for the prefer-const lint. Other codes (`E0014` undefined type, `E0015` method not found, `E0016` field not found) have no fix. Reads `report.or(last_good_analysis)` so fixes stay live mid-edit. |
| `codeAction/resolve` | Not planned | Actions ship fully resolved. |
| `textDocument/rename` | Partial | Locals, parameters, free functions; the `WorkspaceEdit` groups edits **per URI**, so a project-wide rename touches every file that references the symbol. Methods, fields, types are refused with a structured error. |
| `textDocument/prepareRename` | Implemented | `rename::prepare` returns `RangeWithPlaceholder` from `word_at_offset` over the rope, so the client validates the target before prompting. |
| `textDocument/formatting` / `rangeFormatting` / `onTypeFormatting` | Not planned | No formatter today. |

## Highlighting + hints

| Method | Status | Notes |
|---|---|---|
| `textDocument/semanticTokens/full` | Implemented | 14 token types (see [`semantic-tokens.md`](semantic-tokens.md)). Per-identifier scoping via `HirCallExpr.callee_span` / `HirStructInit.name_span`. |
| `textDocument/semanticTokens/full/delta` | Planned | Currently always sends the full token vector. |
| `textDocument/semanticTokens/range` | Planned | Currently `range: Some(false)` in capabilities. |
| `textDocument/inlayHint` | Partial | Type annotations on `let`. Parameter-name hints at call sites + lambda return types are planned. |
| `inlayHint/resolve` | Not planned | Hints ship fully populated. |

## Hierarchy

| Method | Status | Notes |
|---|---|---|
| `textDocument/prepareCallHierarchy` + `callHierarchy/{incoming,outgoing}` | Planned | Important for navigation. |
| `textDocument/prepareTypeHierarchy` + `typeHierarchy/{subtypes,supertypes}` | Planned | Important for interfaces. |

## Folding + selection

| Method | Status | Notes |
|---|---|---|
| `textDocument/foldingRange` | Implemented (`folding.rs`) | Function bodies, type declarations, multi-line blocks. |
| `textDocument/selectionRange` | Implemented (`selection.rs`) | Smart-expand through the enclosing HIR spans. |

## Workspace

| Method | Status | Notes |
|---|---|---|
| `workspace/didChangeConfiguration` | Not planned | Client-side settings (`axle.inlayHints.*`, `axle.completion.snippets`, …) are applied through VS Code middleware filters; the server has no settings to receive. |
| `workspace/didChangeWatchedFiles` | Planned | Required to invalidate per-document caches when a file is edited outside the editor. |
| `workspace/configuration` | Not planned | Same rationale as `didChangeConfiguration`. |
| `workspace/executeCommand` | Not planned | No custom commands today. |
| `workspace/applyEdit` | Not planned (server side) | Server doesn't initiate edits — `rename` returns a `WorkspaceEdit` and the client applies it. |

## Misc

| Method | Status | Notes |
|---|---|---|
| `textDocument/linkedEditingRange` | Not planned | Low priority. |
| `textDocument/documentLink` | Planned | `use std::…` paths would benefit from click-through. |
| `textDocument/codeLens` | Planned | "N references" on top of functions. |
| `textDocument/moniker` | Not planned | Out of scope. |
| `textDocument/inlineValue` | Not planned | Debugger scope. |

## See also

- [`README.md`](README.md) — LSP architecture overview
- [`semantic-tokens.md`](semantic-tokens.md) — token type catalogue
- [`completion.md`](completion.md) — context detection details
- `crates/axle_lsp/README.md` — module map
