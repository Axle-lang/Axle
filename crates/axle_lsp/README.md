# axle_lsp

**Layer L4** — Language Server Protocol implementation.

Long-running process speaking LSP over stdio. Reuses `axle_sema` in `PipelineConfig::for_lsp()` mode (skips non-essential transforms for speed).

## Public surface

Library exports `AxleLanguageServer::new(client)` (`server.rs`). Binary: `axle-lsp` (`src/bin/axle-lsp.rs`). Configure your editor to launch the binary as the LSP server for `.axle` files.

## Capabilities

| Feature | File |
|---|---|
| Diagnostics (push) | `diagnostics.rs` — sema errors → `Diagnostic` |
| Completion | `completion.rs` — identifier + member + keyword + stdlib |
| Hover | `hover.rs` — type info + doc comments |
| Go to definition | `goto.rs` |
| Find references | `references.rs` |
| Rename | `rename.rs` |
| Document symbols | `document_symbols.rs` |
| Workspace symbols | `workspace_symbols.rs` |
| Semantic tokens | `semantic_tokens.rs` — semantic highlighting |
| Inlay hints | `inlay_hints.rs` — inferred types, param names |
| Signature help | `signature_help.rs` |
| Code actions | `code_actions.rs` — quick fixes |

## Module map

| File | Role |
|---|---|
| `bin/` | Binary entrypoint (stdio LSP server) |
| `server.rs` | LSP dispatch + capabilities advertisement |
| `document.rs` | Per-file analysis cache (text, AST, HIR, span index) |
| `analysis.rs` | Sema invocation in LSP mode + result caching |
| `conversions.rs` | `axle_diagnostics::Span` ↔ LSP `Range` |
| `stdlib.rs` | Stdlib symbol surface for completion / hover |
| `logging.rs` | tracing setup, log to stderr (never stdout — would corrupt LSP) |

## Invariants

- **stdout is reserved for LSP frames** — all logging goes to stderr
- Per-file analysis is incremental — only re-analyse changed file + reverse-deps
- LSP responses must complete within ~100ms for the common case (cached HIR)
- Crashes are non-fatal — server logs and continues serving other requests

## Dependencies

L1-L3: `axle_diagnostics`, `axle_lexer`, `axle_parser`, `axle_hir`, `axle_sema`, `axle_stdlib` (for prelude + symbol lookup). No direct dep on `axle_codegen`, `axle_runtime`, or `axle_ast` (the AST is reached via `axle_sema`).

External: `tower-lsp`, `tokio`, `dashmap` (concurrent document cache), `ropey` (rope-backed text buffer), `tracing` + `tracing-subscriber` (stderr logging), `bincode` (stdlib metadata load).

## Run

```bash
cargo run -p axle_lsp --bin axle-lsp
```

## See also

- `.claude/roadmap/lsp-roadmap.md` — pending LSP capabilities
- `.claude/docs/sema/pipeline/config.md` — `PipelineConfig::for_lsp`
