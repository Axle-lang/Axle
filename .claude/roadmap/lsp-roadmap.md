# LSP Roadmap — `axle_lsp`

Reference spec: `.claude/docs/specs/12-TOOLING-LSP.md`.

L.PRE.1 through L.4 are all landed; the crate ships every handler
Phase 1-4 of the spec describes. Analysis is now **project-aware**:
the active file's import closure (sibling modules + `axle.toml`
dependencies) compiles as one unit via `analysis::analyze_project`
over the shared `axle_project` crate, so `use crate::…` resolves and
goto / references / `workspace/symbol` / import completion cross files.
Phase 5 (salsa) is the remaining scope.

---

## Phase 5 — Salsa incremental layer

Spec §6-10. The per-URI debounce (150 ms) in `server::reanalyze`
plus `spawn_blocking` handles most per-keystroke latency, but files
> 1 000 lines still re-run the full analysis pipeline on every
change. True incremental re-analysis (only re-lower changed
functions) requires:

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
- **Cross-file rename** — rename is single-file today; a project-unit
  rename emits a multi-file `WorkspaceEdit` keyed per source URI.
- **Find-impl / typeDefinition / hierarchies** — `implementation`,
  `typeDefinition`, call & type hierarchy; the project-unit `HirProgram`
  + `SpanIndex` already give the cursor's type and cross-file spans.
- **`documentHighlight` / `foldingRange` / `selectionRange`** — common
  single-document features still absent.
- **`completionItem/resolve`** — lazy doc/detail population to shrink the
  completion payload.
- **Formatter** (`textDocument/formatting`) — pipe through `axle_fmt`
  (future crate).

The **VSCode extension** is shipped (`editors/vscode/`): LSP client,
TextMate grammar, semantic-token theming, inlay-hint / completion
middleware toggles, tasks, status bar. Polish: a marketplace icon, a
get-started walkthrough, and a `@vscode/test-electron` smoke harness.

Scope: 1-2 weeks. Not blocked on anything external.

---

## Invariants to preserve

- `Document.last_good_analysis` — survives error states so code
  actions and completion keep working while the user types. Do
  not key them off the latest analysis only.
- Panic-safe handlers — every tower-lsp entry point must catch
  panics in the work function so one bad file doesn't kill the
  server.
- Tracing → stderr (never stdout) — stdout is reserved for the
  LSP protocol frames.
