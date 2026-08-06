# axle_lsp

**Layer L4** — Language Server Protocol implementation.

Long-running process speaking LSP over stdio. Drives `axle_sema`
through `AnalyzeOptions::for_lsp()` (the `inline_trivial` transform
disabled so hover / signature-help / goto-def land on the user's
source bytes).

## Public surface

Library exports `AxleLanguageServer::new(client)` (`server.rs`).
Binary: `axle-lsp` (`src/bin/axle-lsp.rs`). Configure your editor
to launch the binary as the LSP server for `.axle` files.

## Capabilities

Status legend : ✓ implemented, ◐ partial, ☐ planned.

| Feature                           | Status                                                            | File                   |
|-----------------------------------|-------------------------------------------------------------------|------------------------|
| Diagnostics (push)                | ✓                                                                 | `diagnostics.rs`       |
| Hover                             | ◐ (no doc comments)                                               | `hover.rs`             |
| Goto definition                   | ◐ (no cross-file)                                                 | `goto.rs`              |
| Find references                   | ◐ (locals / params / free fns)                                    | `references.rs`        |
| Rename                            | ◐ (locals / params / free fns ; methods / fields / types refused) | `rename.rs`            |
| Prepare rename                    | ☐ stub returns None                                               | `rename.rs`            |
| Document symbols                  | ✓                                                                 | `document_symbols.rs`  |
| Workspace symbols                 | ◐ (open documents only)                                           | `workspace_symbols.rs` |
| Completion                        | ✓ context-aware (`.` / `::` / `use` / `:` / `new` / bare)         | `completion/`        |
| Signature help                    | ◐ (active_parameter index always points at last arg)              | `signature_help/`    |
| Code actions                      | ◐ (E0002 only)                                                    | `code_actions.rs`      |
| Semantic tokens (full)            | ✓ 14 token types, per-identifier scoping                          | `semantic_tokens/`   |
| Semantic tokens (delta / range)   | ☐                                                                 | —                      |
| Inlay hints                       | ◐ (let-type only)                                                 | `inlay_hints.rs`       |
| Type / impl / declaration         | ☐                                                                 | —                      |
| Document highlight                | ☐                                                                 | —                      |
| Folding / selection range         | ☐                                                                 | —                      |
| Call / type hierarchy             | ☐                                                                 | —                      |
| Formatting                        | ☐ (no formatter)                                                  | —                      |
| `workspace/didChangeWatchedFiles` | ☐                                                                 | —                      |

Full matrix with rationale in
[`.claude/docs/lsp/capabilities.md`](../../../.claude/docs/lsp/capabilities.md).

## Module map

| File                   | Role                                                                  |
|------------------------|-----------------------------------------------------------------------|
| `bin/axle-lsp.rs`      | Binary entrypoint (stdio JSON-RPC)                                    |
| `server.rs`            | LSP dispatch + capabilities advertisement                             |
| `document.rs`          | Per-file state (rope + `AnalysisReport` + `last_good_analysis`)       |
| `analysis.rs`          | Sema invocation in LSP mode + result caching                          |
| `conversions.rs`       | `axle_diagnostics::Span` ↔ LSP `Range`                                |
| `diagnostics.rs`       | `SemanticError` / `ParseError` / `LexError` → `lsp_types::Diagnostic` |
| `hover.rs`             | Type + kind rendering                                                 |
| `goto.rs`              | `textDocument/definition`                                             |
| `references.rs`        | `textDocument/references`                                             |
| `rename.rs`            | `rename` + `prepareRename`                                            |
| `completion/`        | Contextual completion dispatch                                        |
| `signature_help/`    | Enclosing-call resolution + signature rendering                       |
| `code_actions.rs`      | Diagnostic-driven quick-fixes                                         |
| `document_symbols.rs`  | Outline tree from `HirTypeDef.span` + per-child spans                 |
| `workspace_symbols.rs` | Cross-document substring match                                        |
| `semantic_tokens/`   | HIR → LSP token deltas (callee_span / name_span based)                |
| `inlay_hints.rs`       | Inferred types on `let`                                               |
| `stdlib.rs`            | Stdlib metadata loader (OnceLock + bincode)                           |
| `logging.rs`           | tracing subscriber → stderr                                           |

## Invariants

- **stdout is reserved for LSP frames.** All logging goes to stderr.
- **Sema is the source of truth.** No type / scope / overload /
  ownership logic in the LSP — every decision originates upstream.
- **Identifier spans.** Per-identifier handlers (semantic tokens,
  goto-def) use `HirCallExpr.callee_span` /
  `HirStructInit.name_span` / `HirTypeDef.span`, never the
  whole-expression `expr.span`. See
  [`.claude/docs/lsp/identifier-spans.md`](../../../.claude/docs/lsp/identifier-spans.md).
- **Crashes are non-fatal.** Each handler runs under
  `panic::catch_unwind`; on panic the request returns its fallback
  value and the server keeps serving.

## Dependencies

L1–L3 : `axle_common`, `axle_diagnostics`, `axle_ast`, `axle_hir`,
`axle_lexer`, `axle_parser`, `axle_project` (project discovery +
import resolution, shared with the CLI), `axle_sema`, `axle_stdlib`
(prelude + symbol lookup). No direct dep on `axle_codegen` or
`axle_runtime` — the LSP never lowers to LLVM.

External : `tower-lsp`, `tokio`, `dashmap` (concurrent document
cache), `ropey` (rope-backed text), `tracing` +
`tracing-subscriber` (stderr logging), `bincode` (stdlib metadata
load).

## Run

```bash
cargo run -p axle_lsp --bin axle-lsp
```

## See also

- [`.claude/docs/lsp/`](../../../.claude/docs/lsp/) — protocol-level
  documentation (capabilities, semantic tokens, completion,
  identifier spans, VS Code extension)
- [`.claude/docs/sema/pipeline/config.md`](../../../.claude/docs/sema/pipeline/config.md)
  — the `AnalyzeOptions::for_lsp` preset
- [`editors/vscode/`](../../../editors/vscode/) — reference client
