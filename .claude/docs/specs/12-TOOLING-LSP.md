# 12 — Tooling: Language Server (`axle_lsp`)

> Architecture of the Axle Language Server. This document describes
> what `axle_lsp` does on top of `tower-lsp`, not the LSP protocol
> itself — protocol semantics live in the official LSP specification.

## Purpose

`axle_lsp` is the editor-facing tooling layer. It wraps the full
compilation pipeline (`lexer → parser → sema`) and exposes hover,
go-to-definition, completion, diagnostics, document symbols,
references, rename, semantic tokens, inlay hints, signature help,
code actions, and workspace symbols over JSON-RPC.

Layer: **L4** — handlers. Consumes the public APIs of `axle_lexer`,
`axle_parser`, `axle_sema`, `axle_hir`, `axle_diagnostics`, and the
embedded stdlib metadata from `axle_stdlib`. Emits no IR, never
spawns a subprocess.

Pipeline reference: see `04-SEMA.md` for AST → HIR + the
`SpanIndex`, `06-CODEGEN.md` for what comes after (which the LSP
deliberately does *not* run), and `13-ERROR-MESSAGES.md` for the
diagnostic catalogue surfaced verbatim through `publishDiagnostics`.

---

## Crate Layout

```
crates/axle_lsp/src/
├── lib.rs                Module catalogue + scope statement
├── bin/axle-lsp.rs       Stdio entry point (tokio + tower-lsp Server)
├── server.rs             tower-lsp dispatcher: AxleLanguageServer + LanguageServer impl
├── document.rs           Per-file state: rope + cached AnalysisReport + last_good_analysis
├── analysis.rs           analyze_once: source → AnalysisReport (lex/parse/sema bundled)
├── conversions.rs        LSP Position ↔ rope byte offset, axle-LspRange → tower-LspRange
├── stdlib.rs             OnceLock-cached deserialisation of axle_stdlib::STDLIB_METADATA
├── logging.rs            tracing → stderr (stdout is reserved for JSON-RPC)
│
├── diagnostics.rs        Lex / parse / sema errors → lsp_types::Diagnostic
├── hover.rs              textDocument/hover
├── goto.rs               textDocument/definition
├── completion.rs         textDocument/completion
├── signature_help.rs     textDocument/signatureHelp
├── references.rs         textDocument/references
├── rename.rs             textDocument/{prepareRename,rename}
├── inlay_hints.rs        textDocument/inlayHint
├── semantic_tokens.rs    textDocument/semanticTokens/full
├── document_symbols.rs   textDocument/documentSymbol
├── workspace_symbols.rs  workspace/symbol
└── code_actions.rs       textDocument/codeAction (E0002 quick fixes)
```

### Module Roles

| Module | Responsibility |
|--------|----------------|
| `server` | The single `AxleLanguageServer` struct. Implements `tower_lsp::LanguageServer`. Each handler is wrapped in `catch_unwind` so a bug in one request can't poison the process. Owns the `DashMap<Url, Document>` document store. |
| `document` | One `Document` per open URI: `Rope` for incremental edits, integer `version` for stale-result rejection, cached `AnalysisReport`, and `last_good_analysis` (preserved across breaking edits — see "Stale Analysis" below). |
| `analysis` | The single entry point that runs lex → parse → sema and bundles the outputs into `AnalysisReport`. Owns the `SourceMap` so every emitted `Span` resolves through the same `SourceId`. |
| `conversions` | LSP `Position` (line + UTF-16 character) ↔ rope byte offset. UTF-16 vs UTF-8 caveat documented in-source; correct for ASCII, revisit when non-ASCII identifiers land. |
| `stdlib` | Lazy `OnceLock` deserialisation of the bincode-encoded `STDLIB_METADATA`. Borrowed by sema via `AnalyzeOptions::with_stdlib`. |
| `logging` | Configures `tracing` → stderr only. Never stdout (LSP reserves it for JSON-RPC framing). |
| `diagnostics` | Converts every stage's typed error to `lsp_types::Diagnostic`. Spans that fail to map fall back to a zero-length range at origin rather than dropping the diagnostic. |
| Per-feature handlers | One file per LSP request kind, each consuming the cached `AnalysisReport`. See "Handler Anatomy" below. |

---

## Document Lifecycle

```
didOpen(uri, text, version)
   └── insert Document { rope, version, report: None, last_good_analysis: None }
   └── reanalyze(uri)

didChange(uri, full_text, version)              // sync kind = FULL
   └── document.replace_all(text, version)      // clears `report`,
   │                                            // keeps `last_good_analysis`
   └── reanalyze(uri)

didClose(uri)
   └── remove Document
```

`reanalyze` is the only mutator: it calls `analyze_once`, replaces
the cached `AnalysisReport`, refreshes `last_good_analysis` if sema
succeeded, and pushes diagnostics. Every other handler is a pure
read against the cached report.

Sync kind is `FULL` (not `INCREMENTAL`). The rope still lives in
`Document` because handlers need it for `position_to_offset`; a
future patch can flip to incremental without touching handlers as
long as `Rope::edit` is kept in sync with the LSP delta payloads.

### Stale Analysis Window

Between `didChange` clearing `report` and `reanalyze` repopulating
it, handlers see `report = None` and respond with a "no info"
fallback (empty list / `None` hover). `last_good_analysis` survives
the clear so quick fixes and completion can still suggest user-
declared names while sema is broken — names stay valid even when
byte offsets don't, and handlers that need positions read them from
the *current* diagnostic, not from the stale HIR.

---

## Analysis Pipeline

`analyze_once(source: &str, path: &str) → AnalysisReport`:

```
SourceMap::new()
   └── source_id ← add_file(path, source)
   ↓
tokenize_with_source(source, source_id)         // axle_lexer
   ├── err → AnalysisReport { lex_errors, … }
   ↓
parse(tokens)                                    // axle_parser
   ├── err → AnalysisReport { parse_errors, … }
   ↓
analyze_with_opts(&program, opts)                // axle_sema
   │   opts: with_stdlib(&stdlib).with_inline_trivial(false)
   ├── err → AnalysisReport { semantic_errors, … }
   └── ok  → AnalysisReport {
                 analysis: Some(Analysis {
                     hir,
                     span_index: SpanIndex::build(&hir),
                 }),
                 …
             }
```

The pipeline runs **start-to-finish on every edit**. There is no
incremental cache yet; the planned salsa migration is tracked in
`.claude/roadmap/lsp-roadmap.md`. For files under ~1 kLOC the cold
re-run is fast enough to keep diagnostics responsive.

`with_inline_trivial(false)` is critical: inlining wipes call-site
information the LSP needs for goto-def and signature help. Codegen
re-enables it (see `06-CODEGEN.md`).

---

## SpanIndex (Source-Position Queries)

The `SpanIndex` lives in `axle_sema::span_index` and is built once
per successful sema run. It is the only mechanism the LSP uses to
turn a cursor position into an HIR node:

```
SpanIndex::build(&hir)
    ↓
span_index.smallest_enclosing(source_id, byte_offset) → Option<HirNodeId>
```

`HirNodeId` is the discriminator HIR uses for *expression* identity.
Statement nodes do not carry node ids — handlers that need to
resolve a cursor on a statement walk back to the smallest enclosing
expression. This is intentional: every meaningful "navigate to" or
"hover what is this" target is an expression in well-formed HIR.

See `04-SEMA.md` §SpanIndex for the index's data structure and how
overlapping spans are resolved (innermost wins).

---

## Handler Anatomy

Every read-only handler follows the same skeleton:

```
1. Borrow `Document` from the DashMap under the request's URI.
2. Borrow the cached `AnalysisReport`; bail out with a no-op
   response if it's `None`.
3. Convert the LSP `Position` to a byte offset via
   `conversions::position_to_offset(&doc.rope, pos)`.
4. Resolve to an HIR node via `SpanIndex::smallest_enclosing`.
5. Walk the HIR (typically with `axle_hir::HirVisit`) to extract
   whatever the handler needs.
6. Convert any `Span` back to an LSP range via
   `report.source_map.span_to_lsp_range(span)` then
   `conversions::to_tower_range(...)`.
```

The split between steps 4 and 5 is deliberate: the index gives you
a node id, but the HIR lookup is feature-specific (hover wants an
`HirExpr`, goto-def also wants the enclosing `HirFunction`,
references walks the whole program). `axle_hir` exposes
`walk_hir_program` / `walk_hir_expr` plus the `HirVisit` trait —
handlers implement small visitors with collector state and run them
against the cached HIR.

### Per-Handler Notes

| Handler | What it walks for | Notable behaviour |
|---------|-------------------|-------------------|
| `hover` | The `HirExpr` whose `id == node_id` | Renders type + kind in a markdown code block. Statements return `None`. |
| `goto` | `(HirExpr, Option<&HirFunction>)` | Resolves locals/params via the enclosing function, functions/methods via top-level lookup, fields via the receiver type, types via the type table. Single `Location` (no symbol-table fan-out yet). |
| `references` | Whole-program HIR walk | Collects every `HirExpr` referencing the same `LocalId` / `ParamId` / function name. |
| `rename` | Same as references | `prepareRename` validates identifier syntax and refuses stdlib + synthetic ctors. Emits a single-file `WorkspaceEdit`. |
| `completion` | Three sources merged | (1) hard-coded keyword list, (2) every stdlib export from `StdlibMetadata`, (3) user-declared top-level functions and types. No context detection — member access after `.` is a future phase. |
| `signature_help` | The containing `Call` | Renders parameters with active-parameter highlighting based on commas already typed. |
| `inlay_hints` | `let` declarations in range | `: T` labels filtered to the visible range to avoid flooding the editor. |
| `semantic_tokens` | Every classified `HirExpr` | Emits LSP delta-compressed token stream over `[VARIABLE, PARAMETER, FUNCTION, METHOD, PROPERTY, TYPE, STRING, NUMBER]`. Full-document only; ranged variant deferred. |
| `document_symbols` | Top-level decls | Outline of classes, structs, enums, interfaces, top-level functions. |
| `workspace_symbols` | Every open document | Fuzzy-matches the query against every cached `AnalysisReport`. Result span-checks each match against its source's `SourceMap`. |
| `code_actions` | Diagnostics in range | Currently just `E0002 unknown identifier` quick fixes — Levenshtein-closest user-declared symbol from the HIR (or `last_good_analysis` if sema is broken). |

---

## Diagnostics

`diagnostics::collect(report)` flattens every stage's errors into a
single `Vec<Diagnostic>`:

```
lex_errors      → severity ERROR, source = "axle"
parse_errors    → severity ERROR, source = "axle", message includes hint when present
semantic_errors → severity ERROR, source = "axle", code = E0xxx (NumberOrString)
```

Every error type carries a `Span`. The `SourceMap` resolves it to
an LSP `LspRange` via `span_to_lsp_range`. Spans that fail to
resolve (anonymous source id, offset past EOF) fall back to a
zero-length range at `(0, 0)` — better than dropping the diagnostic
silently.

Severity is currently uniform `ERROR`. Sema warnings (when they
land in `axle_sema`) will translate to `WARNING` here without
schema changes. See `13-ERROR-MESSAGES.md` for the source-of-truth
catalogue and hint conventions.

---

## Server Capabilities

The `initialize` response advertises:

| Capability | Value |
|------------|-------|
| `text_document_sync` | `FULL` |
| `hover_provider` | yes |
| `definition_provider` | yes |
| `completion_provider` | trigger characters declared via `CompletionOptions` |
| `signature_help_provider` | trigger characters: `(`, `,` |
| `references_provider` | yes |
| `rename_provider` | with `prepare_provider = true` |
| `document_symbol_provider` | yes |
| `workspace_symbol_provider` | yes |
| `inlay_hint_provider` | yes |
| `semantic_tokens_provider` | full only, no range |
| `code_action_provider` | yes |

Anything not in the table is deliberately absent and tracked in
`.claude/roadmap/lsp-roadmap.md`.

---

## Resilience

Two layers protect the server from a single bad request killing
the process:

1. **`server::with_doc(uri, fallback, |doc| …)`** wraps every
   handler body in `std::panic::catch_unwind(AssertUnwindSafe(…))`.
   A panic inside a handler logs at ERROR with the URI and returns
   the fallback — typically `None` or an empty list.
2. **Stage-bailing in `analyze_once`** means a lex error short-
   circuits before the parser ever runs. Handlers that need HIR
   gracefully return `None` when `analysis` is `None`.

Together these ensure that no malformed input — empty buffer,
millions of unmatched braces, encoding quirks — can crash the
server. Worst case the user gets a degraded but functional editor
until the next clean compile.

---

## Out of Scope (Tracked Elsewhere)

The following are deliberately **not** part of the current crate
and are tracked in `.claude/roadmap/lsp-roadmap.md`:

- **Salsa incremental layer.** Every request re-runs the full
  pipeline today; salsa would memoise lex / parse / sema by
  source-fingerprint.
- **Parser error recovery.** Sema currently bails on the first
  error; `last_good_analysis` keeps hover and completion alive.
- **Multi-file workspace.** `workspace_symbols` already iterates
  open documents, but cross-file goto / references will require
  a project-wide symbol index.
- **VSCode extension.** Lives in a separate repo / package.
- **Source formatter** (`axle fmt`).
- **Proper UTF-16 ↔ UTF-8 conversion** in `conversions.rs` —
  the one-function fix is documented inline.

---

## Validation

- [ ] `cargo build -p axle_lsp` and `cargo build --bin axle-lsp` clean.
- [ ] `cargo test -p axle_lsp` green.
- [ ] `axle-lsp` starts via stdio, responds to `initialize`, and
      advertises the capabilities listed above.
- [ ] Editing a file with a sema error keeps hover / completion
      functional via `last_good_analysis`.
- [ ] A panic inside a handler logs at ERROR and the server
      continues serving subsequent requests.
- [ ] `publishDiagnostics` fires after every `didOpen` /
      `didChange`, with at least one `code: E0xxx` diagnostic on a
      known sema failure (cross-check against
      `13-ERROR-MESSAGES.md`).
- [ ] `goto definition` resolves locals, params, top-level
      functions, methods, fields, and type names within the open
      document.
