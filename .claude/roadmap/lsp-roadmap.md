# LSP Roadmap — `axle_lsp`

Docs: `.claude/docs/lsp/` — `README.md` (architecture), `capabilities.md`
(per-method matrix), `completion.md`, `hover.md`, `lints.md`,
`semantic-tokens.md`, `identifier-spans.md`, `doc-comments.md`,
`project-model.md`, `vscode-extension.md`.

The crate ships every Phase 1-4 handler. Analysis is **project-aware**:
the active file's import closure (sibling modules + `axle.toml`
dependencies) compiles as one unit via `analysis::analyze_project` over
the shared `axle_project` crate, so `use crate::…` resolves and goto /
references / `workspace/symbol` / import completion cross files. Each
`didChange` re-runs the full lex → parse → sema pipeline on a rope
snapshot, debounced per URI (`dispatch::reanalyze`, ~150 ms settle) and
off the async reactor; a generation + version guard drops a stale result
when a newer edit supersedes it. Handlers are panic-trapped
(`with_doc` → `catch_unwind`), so one bad file never kills the server.

This file is the **forward-looking** ledger: what is *not* yet done, in
priority order, each item scoped to the serving module. The shipped
surface lives in `capabilities.md` (the per-method matrix is the source
of truth for "what exists"); don't duplicate it here.

---

## P0 — Phase 5: Salsa incremental layer

The single largest remaining scope. The per-URI debounce plus
`spawn_blocking` hides most per-keystroke latency, but a file > ~1 kLOC
re-runs the **entire** pipeline on every change (`analysis::analyze_once`
is start-to-finish, no memoisation), and a `didSave` re-analyses every
open document in the project unit. True incremental re-analysis (re-lower
only the functions that changed) needs:

- [ ] **Stable `FunctionId`s across edits.** `HirProgram` already uses
      monotonic `FunctionId`, but a re-parse reassigns them. Salsa's
      interning + dependency tracking gives the cross-edit invariant
      "the same AST input ⇒ the same id".
- [ ] **Parse-tree diff.** Identify which function bodies actually
      changed so only their `HirFunction` slot is re-lowered while
      siblings stay untouched.
- [ ] **Selective re-lowering.** With a salsa-owned `HirProgram`, the
      analysis queries each function's "dirty" flag and skips the clean
      ones; the cached `Analysis` keeps the stale `HirFunction` values.
- [ ] **Salsa database wiring.** Introduce the database type, the query
      groups (parse, lower, analyse per function), and route
      `analyze_project` through it. Keep the non-salsa `analyze_once`
      path as the cold-start / fallback.
- [ ] **Cross-file invalidation.** A `didSave` on a sibling must
      invalidate only the queries that depend on the changed module, not
      re-analyse the whole unit (today's behaviour).

Acceptance: editing one function in a 5 kLOC file re-lowers one function,
not the file; `cargo test -p axle_lsp` stays green; `last_good_analysis`
fallback semantics preserved (see Invariants).

---

## P1 — Navigation completeness

The resolver covers locals / params / functions cleanly; the
class-member and type axes are partial.

- [ ] **`references` for methods, fields, types.** `references.rs` covers
      locals, parameters, free functions across project files. Method /
      field / type references are not yet collected — needs the same
      span-walk keyed on `HirCallTarget::Method`, `Field`, and `User`
      type occurrences.
- [ ] **`definition` for lambda captures.** `goto.rs` resolves locals,
      params, calls, fields, struct literals, scoped paths, casts, `is`
      checks, and methods. A captured variable inside a lambda body does
      not yet resolve to its outer binding.
- [ ] **Type hierarchy** (`prepareTypeHierarchy` +
      `typeHierarchy/{subtypes,supertypes}`). The implementor graph
      already exists in `type_nav.rs` (powers `implementation`); expose
      it as the formal hierarchy protocol — advertise
      `type_hierarchy_provider`, add the prepare + sub/super handlers,
      stash the `TypeId` in the item `data`. Important for interfaces.
- [ ] **`documentHighlight` write-split for bare-local assignment.**
      `highlight.rs` reports a bare-local assignment as `READ` because
      `HirLValue` carries no source span. Stamp an lvalue span in sema so
      the write can be painted `WRITE`.

---

## P1 — Editing: rename + code actions + formatter

- [ ] **Method / field / type rename.** `rename.rs` refuses these with a
      structured error (`InvalidParams`, "only locals, parameters, and
      user-defined functions are supported"). Lifting the restriction
      needs the method/field/type reference collection from the
      navigation item above, plus the cross-file `WorkspaceEdit` grouping
      that already exists for functions. Keep refusing synthetic
      ctor/dtor and stdlib symbols.
- [ ] **Code actions for `E0014` / `E0015` / `E0016`.** `code_actions.rs`
      fixes `E0002` (undefined variable: "did you mean" + stdlib
      auto-import) and the prefer-const lint. Undefined type (`E0014`),
      method-not-found (`E0015`), field-not-found (`E0016`) have no quick
      fix — add typo-suggestion + import fixes reading the structured
      `SemanticErrorData` payload.
- [ ] **Formatter** (`textDocument/formatting` + `rangeFormatting` +
      `onTypeFormatting`). Blocked on a future `axle_fmt` crate. Once it
      exists, advertise the providers and pipe the rope through it; this
      also unblocks `willSave` / `willSaveWaitUntil`.

---

## P2 — Highlighting + hints

- [ ] **`semanticTokens/full/delta`.** `semantic_tokens.rs` always sends
      the full vector. Add delta responses (advertise the delta option,
      keep a per-document previous-result id, diff the token arrays).
- [ ] **`NAMESPACE` token emission.** Token index 13 is reserved but
      never emitted. Paint `use std::…` path segments once import
      navigation lands (pairs with `documentLink` below).
- [ ] **Inlay hints: parameter names.** `inlay_hints.rs` only emits
      inferred-type hints on `let` / `const`. Add parameter-name hints at
      call sites (the VS Code client already exposes
      `axle.inlayHints.parameterNames`, filtered client-side).
- [ ] **Inlay hints: lambda return types.** Annotate an inferred lambda
      return type.
- [ ] **`documentLink`** for `use std::…` / `use crate::…` paths —
      click-through to the target module.
- [ ] **`codeLens`** — "N references" above functions (reuses the
      reference walk).

---

## P2 — Text sync + workspace

- [ ] **Incremental `didChange` sync** (`TextDocumentSyncKind::INCREMENTAL`).
      Sync kind is `FULL` today — the rope is rebuilt from the whole text
      on each change. Apply ranged edits to the rope instead. Pairs
      naturally with the salsa work (P0) since both reduce per-keystroke
      cost.
- [ ] **Persistent `workspace/symbol` index.** `workspace_symbols.rs`
      substring-matches only across **open** project units (200-result
      cap); a file belonging to no open project is invisible. Build a
      persistent on-disk-or-memory symbol index so closed files are
      searchable.
- [ ] **`$/progress` reporting** for long cold-start analyses of large
      projects (until salsa makes them cheap).

---

## P3 — VS Code extension polish

The extension is shipped and `.vsix`-packageable (`editors/vscode/`):
LSP client, TextMate grammar, 14-type semantic-token theming, inlay-hint
/ completion middleware toggles, four task providers, status bar,
get-started walkthrough. Remaining:

- [ ] **Marketplace icon** (`icon.png`) — not bundled; published without
      one.
- [ ] **Smoke-test harness** (`@vscode/test-electron`) — validation is
      manual (Extension Development Host, F5) today.
- [ ] **DAP / debug adapter** — no debugger today.

---

## Explicitly not planned

Recorded so they aren't re-proposed (see `capabilities.md` for the
rationale per method):

- `completionItem/resolve`, `codeAction/resolve`, `inlayHint/resolve` —
  items ship fully populated; nothing to lazily resolve.
- `workspace/didChangeConfiguration` / `configuration` — client settings
  are applied via VS Code middleware filters; the server holds no state.
- `workspace/executeCommand`, `workspace/applyEdit` (server-initiated) —
  no custom commands; rename returns a `WorkspaceEdit` the client applies.
- `linkedEditingRange`, `moniker`, `inlineValue` — out of scope / low
  priority.

---

## Invariants to preserve

- **`Document.last_good_analysis`** survives error states so code actions
  and name-level completion (`completion::names_analysis`) keep working
  while the user types invalid code. Do not key them off the latest
  analysis only. Position-sensitive handlers (hover, goto, signature
  help) read only the current report — they return empty mid-edit rather
  than resolve against stale bytes.
- **Panic-safe handlers** — every tower-lsp entry point catches panics in
  the work function (`with_doc` → `AssertUnwindSafe` + `catch_unwind`) so
  one bad file doesn't kill the server.
- **Tracing → stderr, never stdout** — stdout is reserved for the LSP
  protocol frames.
- **The LSP is a transcoder.** No sema logic lives in `axle_lsp`; every
  type / scope / overload / ownership / exception decision originates in
  `axle_sema`. Analysis runs under `AnalyzeOptions::for_lsp(stdlib())`
  (`inline_trivial` off, `require_main` off) so handlers see expressions
  as written — removing the toggle breaks hover on inlined identifiers.
- **The semantic-token legend is a wire contract.** Re-ordering or
  removing indices 0-13 is breaking; new types append to the end.
- **A corrupt stdlib metadata blob degrades to an empty table**, never a
  server panic.
