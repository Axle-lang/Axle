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

What the server advertises is `capabilities.rs`, and that file is the answer to
"is X on?" — the matrix explains *why*.

## What is here

`bin/axle-lsp.rs` is the stdio entry point and `server.rs` the dispatch.
`document.rs` holds per-file state — a rope, the current analysis, and the last
one that succeeded — and `analysis.rs` drives sema and caches the result.
`conversions.rs` is the one place a `Span` becomes an LSP `Range`.

Everything else is one module per request family: hover and its doc-comment
rendering, goto and the type/declaration navigations, references, rename,
completion, signature help, code actions and code lenses, document and workspace
symbols, semantic tokens, inlay hints, folding and selection ranges, document
highlight, document links, and the call and type hierarchies. `stdlib.rs` loads
the metadata blob once, `logging.rs` sends tracing to stderr.

## Invariants

- **stdout carries LSP frames and nothing else.** Every log line goes to stderr;
  one stray `println!` desynchronises the protocol and the editor goes silent.
- **Identifier spans, not expression spans.** A per-identifier handler reads
  `HirCallExpr.callee_span`, `HirStructInit.name_span` or `HirTypeDef.span` —
  never the enclosing `expr.span`, which would highlight and rename the whole
  expression. See [`docs/internal/lsp/identifier-spans.md`](../../../docs/internal/lsp/identifier-spans.md).
- **A crash is non-fatal.** Each handler runs under `panic::catch_unwind`; a
  panic returns that request's fallback and the server keeps serving. An editor
  whose language server dies on one malformed buffer is an editor with no
  language server for the rest of the session.
- **No `axle_codegen`.** The LSP never lowers to LLVM, and the dependency graph
  is what keeps it that way. `axle_runtime` it does take, for one constant: the
  runtime metadata blob the stdlib surface is read from (`stdlib.rs`). A data
  table, not the emitter.

## Run

```bash
cargo run -p axle_lsp --bin axle-lsp
```

## See also

- [`docs/internal/lsp/`](../../../docs/internal/lsp/) — capabilities, semantic tokens, completion, identifier spans, the VS Code extension
- [`docs/internal/sema/pipeline/config.md`](../../../docs/internal/sema/pipeline/config.md) — the `for_lsp` preset and what each toggle costs
- [`editors/vscode/`](../../../editors/vscode/) — the reference client
