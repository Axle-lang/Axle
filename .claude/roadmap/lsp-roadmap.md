# LSP Roadmap — `axle_lsp`

Docs: `.claude/docs/lsp/` (architecture, capability matrix, completion,
hover, lints, project model).

The crate ships every Phase 1-4 handler. Analysis is **project-aware**:
the active file's import closure (sibling modules + `axle.toml`
dependencies) compiles as one unit via `analysis::analyze_project`
over the shared `axle_project` crate, so `use crate::…` resolves and
goto / references / `workspace/symbol` / import completion cross files.
Cross-file rename (multi-file `WorkspaceEdit` per URI), `typeDefinition`,
`implementation`, `documentHighlight`, `foldingRange`, `selectionRange`,
the editor lints (unused / prefer-const + quick fixes), memory-behaviour
hover, and the VS Code get-started walkthrough are landed. Phase 5
(salsa) is the main remaining scope.

---

## Phase 5 — Salsa incremental layer

The per-URI debounce in `dispatch::reanalyze` plus `spawn_blocking`
handles most per-keystroke latency, but files > 1 000 lines still
re-run the full analysis pipeline on every change. True incremental
re-analysis (only re-lower changed functions) requires:

1. **Stable `FunctionId`s across edits** — `HirProgram` already
   uses monotonic `FunctionId`, but a re-parse reassigns them.
   Salsa's interning + dependency tracking gives the invariant
   "the same AST input produces the same id, cross-edit".
2. **Parse-tree diff** — identify which functions' bodies
   actually changed so their `HirFunction` slot can be
   re-lowered while siblings stay untouched.
3. **Selective re-lowering** — `HirCodegen::compile` currently
   emits every function body. With a salsa-owned
   `HirProgram`, `compile` queries each function's "dirty" flag
   and skips the clean ones; LLVM's `Module` keeps the stale
   function values from the previous build.

Remaining feature follow-ups (independent of salsa):

- **Call & type hierarchy** — the project-unit `HirProgram` +
  `SpanIndex` already give the cursor's type and cross-file spans.
- **Method / field / type rename** — `rename` refuses them with a
  structured error today.
- **`completionItem/resolve`** — lazy doc/detail population to shrink
  the completion payload.
- **Formatter** (`textDocument/formatting`) — pipe through `axle_fmt`
  (future crate).
- **Semantic tokens: delta / range responses**; **NAMESPACE token**
  emission; and the column encoding — `encode_tokens` resolves columns
  via `SourceMap::locate` (byte columns), so a line with multi-byte
  characters before a token paints it shifted; route through the
  UTF-16 conversion the range handlers use.
- **`workspace/didChangeWatchedFiles`** — invalidate per-document
  caches when a file changes outside the editor.

The **VS Code extension** is shipped (`editors/vscode/`): LSP client,
TextMate grammar, semantic-token theming, inlay-hint / completion
middleware toggles, tasks, status bar, get-started walkthrough.
Polish: a marketplace icon and a `@vscode/test-electron` smoke harness.

---

## Invariants to preserve

- `Document.last_good_analysis` — survives error states so code
  actions and name-level completion keep working while the user
  types. Do not key them off the latest analysis only.
- Panic-safe handlers — every tower-lsp entry point must catch
  panics in the work function so one bad file doesn't kill the
  server.
- Tracing → stderr (never stdout) — stdout is reserved for the
  LSP protocol frames.
