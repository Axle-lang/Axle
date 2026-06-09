# LSP — Language Server Protocol

The `axle_lsp` crate is an L4 handler that runs the same lex → parse →
sema sequence as the CLI and translates the resulting HIR into LSP
wire types. It does **no** sema logic of its own — every type, scope,
overload, ownership, exception decision originates in `axle_sema`. The
LSP is a transcoder.

## Public surface

```rust
pub struct AxleLanguageServer { /* ... */ }

impl AxleLanguageServer {
    pub fn new(client: tower_lsp::Client) -> Self;
}

impl tower_lsp::LanguageServer for AxleLanguageServer { /* ... */ }
```

Binary: `axle-lsp` (`crates/axle_lsp/src/bin/axle-lsp.rs`). Speaks
stdio JSON-RPC via `tower-lsp`. Editors launch the binary; the
extension in `editors/vscode/` is the reference client.

## Navigation

- [`capabilities.md`](capabilities.md) — full LSP method matrix with
  per-method status (implemented / partial / planned / not planned).
- [`semantic-tokens.md`](semantic-tokens.md) — token legend, span
  selection rules, theme integration.
- [`completion.md`](completion.md) — context detection + per-context
  dispatch (member, scoped, import, type position, bare).
- [`identifier-spans.md`](identifier-spans.md) — the HIR
  `callee_span` / `name_span` / `HirTypeDef.span` contract sema
  guarantees and the LSP consumes.
- [`doc-comments.md`](doc-comments.md) — `/** … */` recovery: the shared
  `axle_lexer::doc_scan` primitive, build-time stdlib doc indexing
  (metadata schema v4), and hover / completion surfacing.
- [`vscode-extension.md`](vscode-extension.md) — what the bundled
  `editors/vscode/` extension contributes on top of the protocol.

## Pipeline integration

```
keystroke → didChange → AnalysisReport
                          │
                          ├─ source_map  : SourceMap (1 file = 1 SourceId)
                          ├─ lex_errors  : Vec<LexError>
                          ├─ parse_errors: Vec<ParseError>
                          ├─ semantic_errors: Vec<SemanticError>
                          └─ analysis    : Option<{ hir, span_index }>
```

`Analysis` is `Some` iff every stage (lex, parse, sema) succeeded.
`AnalysisReport` is stashed on the per-document `Document` so
handlers query the cache instead of re-running sema per request.

A second slot, `last_good_analysis`, retains the most recent
successful `Analysis`. Only the `code_action` handler consults it
(via `doc.report.or(doc.last_good_analysis)`) so quick-fixes keep
working while the user types invalid code. Every other handler —
including `completion` — reads only the current `report`; when the
file is mid-edit and sema is failing they return an empty result
rather than report against stale source bytes. Wiring `completion`
to the last-good fallback is planned (see
[`completion.md`](completion.md)).

## Sema configuration

The LSP uses `AnalyzeOptions::for_user().with_inline_trivial(false)`
plus `with_require_main(false)`. The `with_inline_trivial(false)`
toggle selects `PipelineConfig::for_lsp()` inside
`hir_builder/transforms/pipeline.rs`, which disables every transform
that rewrites the HIR shape (`inline_trivial`, `dce`, `peephole`,
`strength_reduce`). The LSP must see expressions as the user wrote
them so hover, signature help, and goto-def land on real source
spans rather than a folded constant or an inlined body.

See [`../sema/pipeline/config.md`](../sema/pipeline/config.md) for
the full per-pass justification.

Analysis is **project-aware**: the active file's import closure
(sibling modules resolved like the compiler — `crate::a::b` →
`<root>/a/b.axle` — plus `axle.toml` path dependencies) is compiled as
one unit (`analysis::analyze_project` over `axle_project`), so
`use crate::…` resolves, goto / references / `workspace/symbol` cross
files, and `use crate::…::|` completion lists local modules. The active
buffer is served unsaved; siblings are read from disk and refreshed on
`didSave`.

## What's planned (not implemented)

- **Incremental (Salsa) layer.** `didChange` is debounced (150 ms) and
  runs off the async reactor, but still re-runs the full pipeline on a
  rope snapshot — no Salsa-style memoisation. Acceptable up to ~3 kLOC.
- **Cross-file rename / hierarchy.** Rename is still single-file;
  `implementation`, `typeDefinition`, and call / type hierarchy are not
  yet provided.

## Layer

L4. Depends on L1–L3 (`axle_diagnostics`, `axle_ast`, `axle_lexer`,
`axle_parser`, `axle_hir`, `axle_sema`, `axle_project`, `axle_stdlib`).
The `axle_ast` dep is the merged multi-file `Program` built in
`analyze_project`; `axle_project` (L3) is the shared module resolver,
also used by `axle_cli`. No direct dep on `axle_codegen` or
`axle_runtime`.

## See also

- [`../sema/README.md`](../sema/README.md) — the layer the LSP
  drives
- [`../sema/pipeline/config.md`](../sema/pipeline/config.md) —
  `for_lsp()` preset
- [`../sema/lowering/ast-to-hir-contract.md`](../sema/lowering/ast-to-hir-contract.md)
  — guarantees the LSP relies on (notably identifier spans)
- `crates/axle_lsp/README.md` — module map
- `editors/vscode/README.md` — reference client
