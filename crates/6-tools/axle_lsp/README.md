# axle_lsp

The language server: a long-running process speaking LSP over stdio, backed by
the same `axle_sema` the compiler runs.

## What it does not do

**No type, scope, overload or ownership logic lives here.** Every answer the
server gives originates upstream, in sema, and the LSP renders it. That is the
whole design: an editor that disagrees with the compiler about what a name means
is worse than an editor with no features, and a second implementation is how the
two come to disagree.

One deliberate difference: sema runs under `AnalyzeOptions::for_lsp()`, which
turns the `inline_trivial` transform **off**. Inlining rewrites a body so an
identifier no longer sits where the user typed it, and hover, goto-definition
and signature help all resolve by position. Removing that toggle breaks hover on
every inlined identifier, which is why it is listed among the repository's
cross-cutting tripwires.

## Capabilities

[`docs/internal/lsp/capabilities.md`](../../../docs/internal/lsp/capabilities.md)
holds the matrix, request by request, with what each is wired to and what is
deliberately not planned. It is the only copy: a second table here would be a
second thing to keep true, and the one that was here had drifted into calling
implemented features "planned".

What the server advertises is `server/capabilities.rs`, and that file is the
answer to "is X on?" — the matrix explains *why*.

## What is here

`bin/axle-lsp.rs` is the stdio entry point. Four folders carry the shared
machinery:

| Folder | Holds |
|---|---|
| `server/` | `server.rs` the dispatch, `requests.rs` / `requests_nav.rs` the handler bodies, `dispatch.rs` the re-analysis machinery, `capabilities.rs`, `logging.rs` (tracing to stderr) |
| `session/` | `document.rs` per-file state — a rope, the current analysis, and the last one that succeeded; `analysis.rs` drives sema and caches the result; `conversions.rs` the one place a `Span` becomes an LSP `Range`; `imports.rs`, `memory.rs`; `stdlib.rs` loads the metadata blob once |
| `navigation/` | goto, references, rename (and its edit plan), document highlight, type navigation, the call and type hierarchies |
| `outline/` | document and workspace symbols, folding and selection ranges, document links, code lenses |

The remaining request families keep their own folder or module root: `hover`
(with its doc-comment recovery, keyword docs and type rendering), `completion`,
`signature_help`, `code_actions` (with the generative actions in `generate.rs`),
`diagnostics` (with `lints.rs`), `semantic_tokens`, `inlay_hints` and
`formatting`. `lib.rs` re-exports every public module at the crate root, so the
folders are an internal grouping and not part of the public path.

## Invariants

- **stdout carries LSP frames and nothing else.** Every log line goes to stderr;
  one stray `println!` desynchronises the protocol and the editor goes silent.
- **Identifier spans, not expression spans.** A per-identifier handler reads
  `HirCallExpr.callee_span`, `HirStructInit.name_span` or `HirTypeDef.span` —
  never the enclosing `expr.span`, which would highlight and rename the whole
  expression. See [`docs/internal/lsp/identifier-spans.md`](../../../docs/internal/lsp/identifier-spans.md).
- **A crash is non-fatal.** Each request handler runs under
  `panic::catch_unwind` and a panic returns that request's fallback; the
  document store's writes and the re-analysis go through `dispatch::trapped`,
  and an analysis that panics clears the file's diagnostics. The server keeps
  serving. An editor
  whose language server dies on one malformed buffer is an editor with no
  language server for the rest of the session.
- **No `axle_codegen`.** The LSP never lowers to LLVM, and the dependency graph
  is what keeps it that way. `axle_runtime` it does take, for one constant: the
  runtime metadata blob the stdlib surface is read from (`session/stdlib.rs`). A data
  table, not the emitter.

## Run

```bash
cargo run -p axle_lsp --bin axle-lsp
```

## See also

- [`docs/internal/lsp/`](../../../docs/internal/lsp/) — capabilities, semantic tokens, completion, identifier spans, the VS Code extension
- [`docs/internal/sema/pipeline/config.md`](../../../docs/internal/sema/pipeline/config.md) — the `for_lsp` preset and what each toggle costs
- [`editors/vscode/`](../../../editors/vscode/) — the reference client
