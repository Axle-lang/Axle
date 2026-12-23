---
name: axle-docs-lsp
description: "The Axle language server (`axle_lsp`) — the capability matrix, semantic tokens, completion, hover rendering, identifier spans on the HIR, doc-comment recovery from source, editor-only lints, the `axle_project` multi-file project model, and the reference VS Code extension. Load for any editor-integrated feature, a position-dependent handler, or a question about what the LSP can and cannot answer."
---

# Axle — language server

The LSP does **no** sema logic of its own: it runs the same lex → parse → sema
chain as the CLI and transcodes the resulting HIR into LSP wire types. Every
type, scope, overload, ownership and exception decision originates in
`axle_sema`.

## Read first

- @docs/internal/lsp/README.md — the public surface, the binary, and the transcoder contract.
- @docs/internal/lsp/capabilities.md — the full method matrix with per-method status (implemented / partial / planned / not planned) and the one place the advertised set is declared.

## Features

- @docs/internal/lsp/semantic-tokens.md — the token legend, span selection rules, theme integration, and the module walk over the cached HIR.
- @docs/internal/lsp/completion.md — how the syntactic context at the cursor selects a completion strategy.
- @docs/internal/lsp/hover.md — the two-step cursor resolution and the up-to-three markdown blocks it assembles.
- @docs/internal/lsp/identifier-spans.md — how position-dependent handlers refer to just the identifier part of a node.
- @docs/internal/lsp/doc-comments.md — both documentation syntaxes recovered from source rather than carried on the HIR, and why.
- @docs/internal/lsp/lints.md — the editor-only diagnostics (`axle.unused`, `axle.unused-mut`) computed from HIR outside the sema diagnostic stream.

## Project and client

- @docs/internal/lsp/project-model.md — multi-file projects resolved by `axle_project`.
- @docs/internal/lsp/jetbrains-extension.md — the thin JetBrains client under `editors/jetbrains/`: file type, fallback colouring, settings, run configurations.
- @docs/internal/lsp/vscode-extension.md — the reference client under `editors/vscode/` and its contribution points.

## Related

- @docs/internal/sema/README.md — the `for_lsp(meta)` preset (trivial inlining disabled, entry point optional) and why hover depends on it.
- @docs/internal/sema/pipeline/config.md — `PipelineConfig::for_lsp()`.
- @docs/internal/fmt/README.md — the formatter the LSP calls for `textDocument/formatting`.
